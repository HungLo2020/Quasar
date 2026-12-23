//! Behaviours: small things that objects do, in an exact order.
//!
//! A behaviour is a component and a function that acts for one entity that
//! has it. Every tick each entity has its turn: it does all of its
//! behaviours in the order they were added to the app, then the next entity
//! has its turn. So everyone sees what those before did, and a game gives
//! the same result every time, on any number of threads.
//!
//! ```
//! use quasar_components::behaviour::{BehaviourAppExt, Dice};
//! use quasar_components::{ComponentsPlugin, Transform};
//! use quasar_ecs::prelude::*;
//! use quasar_runtime::App;
//! use serde::{Deserialize, Serialize};
//!
//! /// Walks about.
//! #[derive(Component, Serialize, Deserialize)]
//! #[require(Dice, Transform)]
//! struct Wander { speed: f32 }
//!
//! fn wander(In(me): In<Entity>, mut all: Query<(&Wander, &mut Dice, &mut Transform)>) {
//!     let Ok((wander, mut dice, mut place)) = all.get_mut(me) else { return };
//!     place.translation.x += wander.speed * dice.range_f32(-1.0..1.0);
//! }
//!
//! /// Is gone after a while.
//! #[derive(Component, Serialize, Deserialize)]
//! struct Lives { ticks: u32 }
//!
//! fn live(In(me): In<Entity>, mut all: Query<&mut Lives>, mut commands: Commands) {
//!     let Ok(mut lives) = all.get_mut(me) else { return };
//!     lives.ticks -= 1;
//!     if lives.ticks == 0 {
//!         commands.entity(me).despawn();
//!     }
//! }
//!
//! let mut app = App::new();
//! app.add_plugins(ComponentsPlugin)
//!     .add_behaviour::<Wander, _>(wander)
//!     .add_behaviour::<Lives, _>(live);
//! let bat = app.world_mut().spawn((Wander { speed: 0.1 }, Lives { ticks: 3 })).id();
//! app.run_ticks(3);
//! assert!(app.world().get_entity(bat).is_err());
//! ```
//!
//! A scene gives an entity its behaviours by name, like all components.
//!
//! # The rules
//!
//! * Entities have their turns in the order they came into the game. The
//!   number of an entity is its [`Turn`]; it is saved with it, so an entity
//!   that slept or was loaded has its old place.
//! * What a behaviour does with `Commands` has happened before the next
//!   behaviour, of the same or another entity, begins.
//! * An entity that is new has its first turn in the next tick.
//! * A behaviour that is taken away in the middle of a turn doesn't act any
//!   more. One that is added acts in the same turn if its place in the order
//!   is still to come, otherwise from the next tick on.
//! * An entity that is despawned, or falls asleep ([`Resting`]), is done.
//! * [Copies](Replica) of what another computer has don't act: that computer
//!   does it for them.
//! * `Changed` and `Added` in a behaviour mean: since the turns of the tick
//!   before began.
//!
//! All turns are taken in [`BehaviourSystems`], in `FixedTick`. A system that
//! must come first is added with `.before(BehaviourSystems)`. In a schedule that
//! runs in the order things were added, the turns come where the first
//! behaviour was added.
use crate::level::Resting;
use crate::multiplayer::Replica;
use quasar_core::Rng;
use quasar_ecs::archetype::ArchetypeId;
use quasar_ecs::change_detection::Tick;
use quasar_ecs::component::ComponentId;
use quasar_ecs::lifecycle::HookContext;
use quasar_ecs::prelude::*;
use quasar_ecs::system::{BoxedSystem, IntoSystem, RunSystemError};
use quasar_ecs::world::DeferredWorld;
use quasar_reflect::{TypeRegistry, short_name};
use quasar_runtime::determinism::{RngStreams, StableHash, entity_seed};
use quasar_runtime::{App, FixedTick};
use quasar_sim::StateHasher;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

/// When all behaviours act, in `FixedTick`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BehaviourSystems;

/// The place of an entity in the order of turns: lower numbers come first.
/// Every entity with a behaviour gets one by itself, higher than all before.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[component(on_insert = came)]
pub struct Turn(
    /// 0 until the first turn begins.
    pub u64,
);

impl StableHash for Turn {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_u64(self.0);
    }
}

/// An entity's own source of chance, which nothing else in the game
/// disturbs. It is an [`Rng`] that starts from the seed of the game (see
/// [`Turns::seed`]) and the entity's [`Turn`], and is saved with it.
///
/// Name it in the behaviour's `#[require(Dice)]`. It is ready from the
/// entity's first turn on; who needs it before gives it a seed with
/// [`Dice::new`].
#[derive(Component, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[require(Turn)]
#[component(on_add = got_dice)]
#[serde(from = "Option<Rng>", into = "Option<Rng>")]
pub struct Dice {
    rng: Rng,
    is_new: bool,
}

impl Dice {
    /// Dice with a seed of the game's choice.
    pub fn new(seed: u64) -> Self {
        Self {
            rng: Rng::seed_from_u64(seed),
            is_new: false,
        }
    }
}

impl Default for Dice {
    fn default() -> Self {
        None.into()
    }
}
impl From<Option<Rng>> for Dice {
    fn from(rng: Option<Rng>) -> Self {
        Self {
            is_new: rng.is_none(),
            rng: rng.unwrap_or_else(|| Rng::seed_from_u64(0)),
        }
    }
}
impl From<Dice> for Option<Rng> {
    fn from(dice: Dice) -> Self {
        (!dice.is_new).then_some(dice.rng)
    }
}
impl Deref for Dice {
    type Target = Rng;
    fn deref(&self) -> &Rng {
        &self.rng
    }
}
impl DerefMut for Dice {
    fn deref_mut(&mut self) -> &mut Rng {
        &mut self.rng
    }
}
impl StableHash for Dice {
    fn stable_hash(&self, h: &mut StateHasher) {
        for word in self.rng.state() {
            h.write_u64(word);
        }
    }
}

fn came(mut world: DeferredWorld, context: HookContext) {
    if let Some(mut queue) = world.get_resource_mut::<Queue>() {
        queue.new.push(context.entity);
    }
}

fn got_dice(world: DeferredWorld, context: HookContext) {
    let is_new = world
        .get::<Dice>(context.entity)
        .is_some_and(|dice| dice.is_new);
    if is_new {
        came(world, context);
    }
}

/// What numbers and dice are given out from (a resource, saved with a game
/// that is saved).
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Turns {
    /// What all [`Dice`] start from. Without one, the seed of
    /// [`Determinism`](quasar_runtime::determinism::Determinism) if the game
    /// has it.
    pub seed: Option<u64>,
    /// The highest number given out.
    last: u64,
}

/// Who has a turn (a resource).
#[derive(Resource, Default)]
struct Queue {
    order: BTreeMap<u64, Entity>,
    /// Those without a place yet, in the order they came.
    new: Vec<Entity>,
}

/// What a behaviour did and how long it took: see [`Behaviours`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BehaviourCost {
    /// How many entities it acted for.
    pub acted: u64,
    /// The time that took. Zero unless [`Behaviours::measure`] is on.
    pub time: Duration,
}

struct Step {
    name: String,
    component: ComponentId,
    act: BoxedSystem<In<Entity>>,
    /// What `act` remembers before its first time.
    never: Tick,
    now: BehaviourCost,
    last_tick: BehaviourCost,
    total: BehaviourCost,
}

/// The behaviours of a game in their order, and what they cost (a resource).
#[derive(Resource, Default)]
pub struct Behaviours {
    /// Takes the time of each behaviour. It costs a little itself, so it is
    /// off until someone wants to know.
    pub measure: bool,
    steps: Vec<Step>,
    /// By archetype, the behaviours that its entities have.
    known: Vec<Box<[u16]>>,
    /// Whoever has one of these does nothing.
    idle: Vec<ComponentId>,
    ticks: u64,
    began: Option<Tick>,
}

/// One behaviour in [`Behaviours::iter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BehaviourInfo<'a> {
    /// The name of its component.
    pub name: &'a str,
    /// What it did in the last tick.
    pub last_tick: BehaviourCost,
    /// What it did in all ticks since the start or
    /// [`Behaviours::start_over`].
    pub total: BehaviourCost,
}

impl Behaviours {
    /// All behaviours in the order in which an entity does them.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = BehaviourInfo<'_>> {
        self.steps.iter().map(|step| BehaviourInfo {
            name: &step.name,
            last_tick: step.last_tick,
            total: step.total,
        })
    }

    /// The behaviours that `entity` has, in order.
    pub fn of<'a>(
        &'a self,
        world: &'a World,
        entity: Entity,
    ) -> impl Iterator<Item = &'a str> + 'a {
        let entity = world.get_entity(entity).ok();
        self.steps
            .iter()
            .filter(move |step| entity.is_some_and(|e| e.contains_id(step.component)))
            .map(|step| step.name.as_str())
    }

    /// For how many ticks [`BehaviourInfo::total`] counts.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// Counts [`BehaviourInfo::total`] from zero again.
    pub fn start_over(&mut self) {
        self.ticks = 0;
        for step in &mut self.steps {
            step.total = BehaviourCost::default();
        }
    }

    /// Puts the named behaviours in this order; the others keep theirs, after
    /// them. For a game that has the order in a file, or a mod that changes
    /// it.
    pub fn set_order(&mut self, names: &[impl AsRef<str>]) -> Result<(), String> {
        for (i, name) in names.iter().map(AsRef::as_ref).enumerate() {
            if !self.steps.iter().any(|step| step.name == name) {
                let all: Vec<_> = self.steps.iter().map(|s| s.name.as_str()).collect();
                return Err(format!(
                    "no behaviour is called '{name}'; there are {}",
                    all.join(", ")
                ));
            }
            if names[..i].iter().any(|other| other.as_ref() == name) {
                return Err(format!("the behaviour '{name}' is in the order twice"));
            }
        }
        let place = |step: &Step| names.iter().position(|n| n.as_ref() == step.name);
        self.steps
            .sort_by_key(|step| place(step).unwrap_or(names.len()));
        self.known.clear();
        Ok(())
    }

    /// Learns about archetypes that are new.
    fn learn(&mut self, world: &World) {
        for archetype in world.archetypes().iter().skip(self.known.len()) {
            let sleeps = self.idle.iter().any(|id| archetype.contains(*id));
            let steps = (0..self.steps.len() as u16)
                .filter(|i| !sleeps && archetype.contains(self.steps[usize::from(*i)].component));
            self.known.push(steps.collect());
        }
    }
}

/// Adds behaviours to an app.
pub trait BehaviourAppExt {
    /// Every entity with a `C` does `act` on its turn, after the behaviours
    /// that were added before. `C` is registered too, so that scenes, saves
    /// and tools know it.
    ///
    /// `act` is a system that is told for whom it acts:
    /// `fn graze(In(me): In<Entity>, …)`.
    fn add_behaviour<C, M>(
        &mut self,
        act: impl IntoSystem<In<Entity>, (), M, System: Send + Sync + 'static>,
    ) -> &mut Self
    where
        C: Component + Serialize + DeserializeOwned;

    /// Like [`add_behaviour`](Self::add_behaviour), but `act` comes right
    /// before the behaviour `Other` of another plugin.
    fn add_behaviour_before<C, Other: Component, M>(
        &mut self,
        act: impl IntoSystem<In<Entity>, (), M, System: Send + Sync + 'static>,
    ) -> &mut Self
    where
        C: Component + Serialize + DeserializeOwned;
}

impl BehaviourAppExt for App {
    fn add_behaviour<C, M>(
        &mut self,
        act: impl IntoSystem<In<Entity>, (), M, System: Send + Sync + 'static>,
    ) -> &mut Self
    where
        C: Component + Serialize + DeserializeOwned,
    {
        types(self).register_component::<C>();
        add::<C>(self, Box::new(IntoSystem::into_system(act)), None);
        self
    }

    fn add_behaviour_before<C, Other: Component, M>(
        &mut self,
        act: impl IntoSystem<In<Entity>, (), M, System: Send + Sync + 'static>,
    ) -> &mut Self
    where
        C: Component + Serialize + DeserializeOwned,
    {
        types(self).register_component::<C>();
        let other = self.world_mut().register_component::<Other>();
        let steps = &self.world_mut().get_resource_or_init::<Behaviours>().steps;
        let Some(at) = steps.iter().position(|step| step.component == other) else {
            let (new, other) = (std::any::type_name::<C>(), std::any::type_name::<Other>());
            panic!("{new} comes before {other}, but that isn't a behaviour yet");
        };
        add::<C>(self, Box::new(IntoSystem::into_system(act)), Some(at));
        self
    }
}

fn types(app: &mut App) -> &mut TypeRegistry {
    app.init_resource::<TypeRegistry>();
    app.world_mut().resource_mut::<TypeRegistry>().into_inner()
}

fn add<C: Component>(app: &mut App, mut act: BoxedSystem<In<Entity>>, at: Option<usize>) {
    let world = app.world_mut();
    let name = short_name(std::any::type_name::<C>());
    let component = world.register_component::<C>();
    if let Err(error) = world.try_register_required_components::<C, Turn>()
        && !matches!(
            error,
            quasar_ecs::component::RequiredComponentsError::DuplicateRegistration(..)
        )
    {
        panic!("add the behaviour {name} before anything has it: {error}");
    }
    act.initialize(world);
    let is_first =
        !world.contains_resource::<Behaviours>() || world.resource::<Behaviours>().steps.is_empty();
    let mut behaviours = world.get_resource_or_init::<Behaviours>();
    let at = at.unwrap_or(behaviours.steps.len());
    let step = Step {
        name,
        component,
        never: act.get_last_run(),
        act,
        now: BehaviourCost::default(),
        last_tick: BehaviourCost::default(),
        total: BehaviourCost::default(),
    };
    behaviours.steps.insert(at, step);
    behaviours.known.clear();
    if is_first {
        app.init_resource::<Turns>().init_resource::<Queue>();
        app.add_systems(FixedTick, run_once.in_set(BehaviourSystems));
    }
}

/// Sets behaviours up.
pub(crate) fn add_to(app: &mut App) {
    let world = app.world_mut();
    let idle = vec![
        world.register_component::<Resting>(),
        world.register_component::<Replica>(),
    ];
    world.get_resource_or_init::<Behaviours>().idle = idle;
    world.init_resource::<Turns>();
    world.init_resource::<Queue>();
    types(app)
        .register_component::<Turn>()
        .register_component::<Dice>()
        .with_default::<Dice>()
        .register_resource::<Turns>();
    #[cfg(feature = "tools")]
    tools::add(app);
}

/// Gives those who are new their place and dice.
fn welcome(world: &mut World, order: &mut BTreeMap<u64, Entity>) {
    let new = std::mem::take(&mut world.resource_mut::<Queue>().new);
    if new.is_empty() {
        return;
    }
    let mut turns = world.resource::<Turns>().clone();
    let streams = world.get_resource::<RngStreams>().map(RngStreams::seed);
    let seed = turns.seed.or(streams).unwrap_or(0);
    // Numbers from a file count before any is given out.
    let highest = new.iter().filter_map(|e| Some(world.get::<Turn>(*e)?.0));
    turns.last = highest.fold(turns.last, u64::max);
    for entity in new {
        let Some(number) = world.get::<Turn>(entity).map(|turn| turn.0) else {
            continue;
        };
        // One that is gone, or has another number by now, holds none.
        let is_taken = order.get(&number).is_some_and(|other| {
            *other != entity && world.get::<Turn>(*other).is_some_and(|t| t.0 == number)
        });
        let mut it = world.entity_mut(entity);
        let mut turn = it.get_mut::<Turn>().expect("it has a turn");
        if number == 0 || is_taken {
            turns.last += 1;
            turn.0 = turns.last;
        }
        let number = turn.0;
        order.insert(number, entity);
        if let Some(mut dice) = it.get_mut::<Dice>()
            && dice.is_new
        {
            *dice = Dice::new(entity_seed(seed, number));
        }
    }
    *world.resource_mut::<Turns>() = turns;
}

/// Every entity has its turn, now. The engine does this in every tick; call it
/// for a game that has a loop of its own, or a test.
pub fn run_once(world: &mut World) {
    let mut order = std::mem::take(&mut world.resource_mut::<Queue>().order);
    welcome(world, &mut order);
    let mut all = std::mem::take(&mut *world.resource_mut::<Behaviours>());
    let began = world.change_tick();
    let before = all.began.replace(began);
    let mut gone = Vec::new();
    for (&number, &entity) in &order {
        if world.get::<Turn>(entity).is_none_or(|t| t.0 != number) {
            gone.push(number);
            continue;
        }
        turn(&mut all, world, entity, before);
    }
    for number in gone {
        order.remove(&number);
    }
    for step in &mut all.steps {
        step.last_tick = std::mem::take(&mut step.now);
        step.total.acted += step.last_tick.acted;
        step.total.time += step.last_tick.time;
    }
    all.ticks += 1;
    // What someone asked for in the middle of it counts.
    let mut behaviours = world.resource_mut::<Behaviours>();
    all.measure |= behaviours.measure;
    *behaviours = all;
    world.resource_mut::<Queue>().order = order;
}

/// Everything `entity` does in this tick.
fn turn(all: &mut Behaviours, world: &mut World, entity: Entity, before: Option<Tick>) {
    let archetype = |world: &World| -> Option<ArchetypeId> {
        Some(world.get_entity(entity).ok()?.archetype().id())
    };
    let Some(mut now) = archetype(world) else {
        return;
    };
    let mut next = 0;
    let mut place = 0;
    loop {
        if now.index() >= all.known.len() {
            all.learn(world);
        }
        let Some(&step) = all.known[now.index()].get(place) else {
            return;
        };
        place += 1;
        if step < next {
            continue;
        }
        next = step + 1;
        let step = &mut all.steps[usize::from(step)];
        let start = all.measure.then(Instant::now);
        step.act.set_last_run(before.unwrap_or(step.never));
        match step.act.run(entity, world) {
            Ok(()) | Err(RunSystemError::Skipped(_)) => {}
            Err(RunSystemError::Failed(error)) => panic!("the behaviour {}: {error}", step.name),
        }
        step.now.acted += 1;
        if let Some(start) = start {
            step.now.time += start.elapsed();
        }
        match archetype(world) {
            None => return,
            Some(same) if same == now => {}
            Some(other) => {
                now = other;
                place = 0;
            }
        }
    }
}

#[cfg(feature = "tools")]
mod tools {
    use super::*;
    use quasar_tools::RemoteExt;
    use serde_json::{Value, json};

    pub fn add(app: &mut App) {
        app.add_remote_query("behaviours", |world, args| {
            if let Some(bits) = args.get("entity") {
                let entity = bits.as_u64().and_then(Entity::try_from_bits);
                let entity = entity.filter(|e| world.get_entity(*e).is_ok());
                let entity = entity.ok_or("no such entity")?;
                let turn = world.get::<Turn>(entity).map(|turn| turn.0);
                let has: Vec<_> = world.resource::<Behaviours>().of(world, entity).collect();
                return Ok(json!({"turn": turn, "behaviours": has}));
            }
            let mut all = world.resource_mut::<Behaviours>();
            if let Some(measure) = args.get("measure").and_then(Value::as_bool) {
                all.measure = measure;
                all.start_over();
            }
            let ticks = all.ticks().max(1) as f64;
            let behaviours: Vec<_> = all
                .iter()
                .map(|b| {
                    let time = b.total.time.as_secs_f64() * 1e6;
                    json!({
                        "name": b.name,
                        "acted": b.last_tick.acted,
                        "us_per_tick": time / ticks,
                        "ns_each": time * 1e3 / b.total.acted.max(1) as f64,
                    })
                })
                .collect();
            Ok(json!({"measure": all.measure, "ticks": all.ticks(), "behaviours": behaviours}))
        });
    }
}
