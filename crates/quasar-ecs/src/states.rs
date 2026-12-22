//! What a game is doing: in a menu, loading, playing, paused.
//!
//! A game names its states in an enum. Systems ask for a state with a run
//! condition and need no checks of their own; [`OnEnter`] and [`OnExit`] run
//! once when a state starts and ends; entities with [`OnlyIn`] go when it
//! ends.
//!
//! States can lie on top of each other. A pause menu is pushed over the
//! running game and popped again: the game's own state never ended, so its
//! entities stay, and [`in_state`] is still true for it. [`on_top`] is only
//! true for the one that was pushed last.
//!
//! ```
//! use quasar_ecs::prelude::*;
//! use quasar_ecs::states;
//!
//! #[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
//! enum Screen { Menu, Playing, Paused }
//!
//! let mut world = World::new();
//! states::add(&mut world, Screen::Menu);
//! states::apply(&mut world);
//! world.spawn(OnlyIn::state(Screen::Playing));
//!
//! world.resource_mut::<NextState<Screen>>().set(Screen::Playing);
//! states::apply(&mut world);
//! world.resource_mut::<NextState<Screen>>().push(Screen::Paused);
//! states::apply(&mut world);
//!
//! let screen = world.resource::<State<Screen>>();
//! assert_eq!(*screen.get(), Screen::Paused);
//! assert!(screen.is_in(Screen::Playing));
//! ```
//!
//! An `App` of `quasar-runtime` applies changes by itself: `app.init_state`
//! adds a kind of state, and a change asked for anywhere happens before the
//! next tick, or at the end of the frame.

use crate::prelude::*;
use crate::schedule::ScheduleLabel;
use std::any::TypeId;
use std::fmt::Debug;
use std::hash::Hash;

pub use quasar_ecs_macros::States;

/// The states of one kind that a game can be in. Derive it for an enum
/// whose variants have no fields.
///
/// An enum with fields (`Level(u32)`) implements it by hand; without
/// [`States::all`] tools can show such a state but not change it.
pub trait States: Clone + Eq + Hash + Debug + Send + Sync + 'static {
    /// Every state, for tools to choose from.
    fn all() -> Vec<Self> {
        Vec::new()
    }

    /// The name tools and files have for it.
    fn name(&self) -> String {
        format!("{self:?}")
    }
}

/// The states a game is in (a resource): at least one, and those that were
/// pushed on top of it.
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct State<S: States> {
    stack: Vec<S>,
}

impl<S: States> State<S> {
    /// The one on top.
    pub fn get(&self) -> &S {
        self.stack.last().expect("there is always one")
    }

    /// Whether the game is in `state`, on top or below.
    pub fn is_in(&self, state: S) -> bool {
        self.stack.contains(&state)
    }

    /// All of them, the lowest first.
    pub fn stack(&self) -> &[S] {
        &self.stack
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Change<S> {
    Set(S, bool),
    Push(S),
    Pop(Option<S>),
}

/// Changes the state (a resource). What is asked for happens before the
/// next tick, or at the end of the frame, in the order it was asked.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct NextState<S: States> {
    changes: Vec<Change<S>>,
}

impl<S: States> Default for NextState<S> {
    fn default() -> Self {
        Self {
            changes: Vec::new(),
        }
    }
}

impl<S: States> NextState<S> {
    /// Goes to `state` and leaves all the others. States the game stays in
    /// neither end nor start again.
    pub fn set(&mut self, state: S) {
        self.changes.push(Change::Set(state, false));
    }

    /// Goes to `state` as if from elsewhere: when the game is already in it,
    /// it ends and starts again. For another try at a level.
    pub fn restart(&mut self, state: S) {
        self.changes.push(Change::Set(state, true));
    }

    /// Puts `state` on top of what the game is in. Nothing happens when it
    /// is already in it.
    pub fn push(&mut self, state: S) {
        self.changes.push(Change::Push(state));
    }

    /// Leaves the state on top, back to the one below. The last one stays.
    pub fn pop(&mut self) {
        self.changes.push(Change::Pop(None));
    }

    /// Leaves `state` and everything on top of it. Nothing happens when the
    /// game isn't in it, or when it is the lowest.
    pub fn leave(&mut self, state: S) {
        self.changes.push(Change::Pop(Some(state)));
    }
}

/// Runs once when a state starts. The [`State`] is already the new one.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct OnEnter<S: States>(pub S);

/// Runs once when a state ends, while the [`State`] is still the old one
/// and its [`OnlyIn`] entities are still there.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct OnExit<S: States>(pub S);

/// Whether a schedule is an [`OnEnter`] or [`OnExit`] of any kind of state.
/// The systems of those run in the order they were added in: what the engine
/// does when a state starts comes before what the game does with it.
pub fn is_transition<L: ScheduleLabel>(_: &L) -> bool {
    #[derive(Clone, PartialEq, Eq, Hash, Debug)]
    struct Any;
    impl States for Any {}
    let kind = |name: &'static str| name.split('<').next();
    let label = kind(std::any::type_name::<L>());
    label == kind(std::any::type_name::<OnEnter<Any>>())
        || label == kind(std::any::type_name::<OnExit<Any>>())
}

/// A run condition: whether the game is in `state`, on top or below. A game
/// with a pause menu over it is still in its own state.
///
/// Without a [`State`] of that kind it is false.
pub fn in_state<S: States>(state: S) -> impl Fn(Option<Res<State<S>>>) -> bool + Clone {
    move |now| now.is_some_and(|now| now.stack.contains(&state))
}

/// A run condition: whether `state` is the one on top, with nothing over
/// it. For what a pause menu should stop even in a shared game, such as
/// steering.
pub fn on_top<S: States>(state: S) -> impl Fn(Option<Res<State<S>>>) -> bool + Clone {
    move |now| now.is_some_and(|now| *now.get() == state)
}

/// Despawns the entity, with its children, when the game leaves a state.
///
/// It holds the name, so that it can be written in a scene file:
/// `"OnlyIn": "Playing"`, or `"OnlyIn": "Screen::Playing"` in a game where
/// two kinds of state have the name.
#[derive(Component, Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OnlyIn(pub String);

impl OnlyIn {
    /// Only for as long as the game is in `state`.
    pub fn state<S: States>(state: S) -> Self {
        Self(full_name(&state))
    }

    fn is<S: States>(&self, state: &S) -> bool {
        match self.0.split_once("::") {
            Some((kind, name)) => kind == kind_name::<S>() && name == state.name(),
            None => self.0 == state.name(),
        }
    }
}

/// The game went to another state (a message, for tools and logs).
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct StateChanged {
    /// The name of the enum.
    pub kind: String,
    /// The names of the states before, the lowest first.
    pub from: Vec<String>,
    pub to: Vec<String>,
}

fn kind_name<S>() -> &'static str {
    let path = std::any::type_name::<S>();
    path.rsplit("::").next().unwrap_or(path)
}

fn full_name<S: States>(state: &S) -> String {
    format!("{}::{}", kind_name::<S>(), state.name())
}

/// One kind of state, for tools that don't know its type.
#[derive(Clone, Debug)]
pub struct StateKind {
    id: TypeId,
    /// The name of the enum.
    pub name: String,
    /// The names of all its states. Empty when it can't tell.
    pub all: Vec<String>,
    now: fn(&World) -> Vec<String>,
    ask: fn(&mut World, &str, Ask) -> bool,
    apply: fn(&mut World) -> bool,
}

/// How [`ask`] changes a state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// [`NextState::set`]
    Set,
    /// [`NextState::push`]
    Push,
    /// [`NextState::leave`]
    Leave,
}

impl StateKind {
    /// The names of the states the game is in, the lowest first.
    pub fn now(&self, world: &World) -> Vec<String> {
        (self.now)(world)
    }
}

/// The kinds of state a game has (a resource), in the order they were added.
#[derive(Resource, Clone, Debug, Default)]
pub struct StateKinds(Vec<StateKind>);

impl StateKinds {
    pub fn iter(&self) -> impl Iterator<Item = &StateKind> {
        self.0.iter()
    }
}

/// Adds a kind of state that starts as `first`. Its [`OnEnter`] runs at the
/// first [`apply`]. Does nothing when the kind is there already.
pub fn add<S: States>(world: &mut World, first: S) {
    let mut kinds = world.get_resource_or_init::<StateKinds>();
    if kinds.0.iter().any(|k| k.id == TypeId::of::<S>()) {
        return;
    }
    kinds.0.push(StateKind {
        id: TypeId::of::<S>(),
        name: kind_name::<S>().to_owned(),
        all: S::all().iter().map(S::name).collect(),
        now: names_now::<S>,
        ask: ask_one::<S>,
        apply: apply_one::<S>,
    });
    let mut next = NextState::default();
    next.set(first);
    world.insert_resource(next);
}

fn names_now<S: States>(world: &World) -> Vec<String> {
    let now = world.get_resource::<State<S>>();
    now.map_or(Vec::new(), |s| s.stack.iter().map(S::name).collect())
}

fn ask_one<S: States>(world: &mut World, name: &str, how: Ask) -> bool {
    let Some(state) = S::all().into_iter().find(|s| s.name() == name) else {
        return false;
    };
    let mut next = world.get_resource_or_init::<NextState<S>>();
    match how {
        Ask::Set => next.set(state),
        Ask::Push => next.push(state),
        Ask::Leave => next.leave(state),
    }
    true
}

/// Asks for a change by name, for tools: `"Paused"`, or `"Screen::Paused"`.
pub fn ask(world: &mut World, name: &str, how: Ask) -> Result<(), String> {
    let kinds = world.get_resource::<StateKinds>().cloned();
    let kinds = kinds.unwrap_or_default().0;
    let (kind, state) = match name.split_once("::") {
        Some((kind, state)) => (Some(kind), state),
        None => (None, name),
    };
    for k in kinds.iter().filter(|k| kind.is_none_or(|n| n == k.name)) {
        if (k.ask)(world, state, how) {
            return Ok(());
        }
    }
    let known: Vec<String> = kinds
        .iter()
        .flat_map(|k| k.all.iter().map(|s| format!("{}::{s}", k.name)))
        .collect();
    Err(if known.is_empty() {
        format!("there is no state \"{name}\"; the game has none to choose from")
    } else {
        let known = known.join(", ");
        format!("there is no state \"{name}\"; there is {known}")
    })
}

/// How often one [`apply`] goes round when entering a state asks for the
/// next. What is left waits for the next one.
const ROUNDS: usize = 16;

/// Does the changes that were asked for: ends the states that are left, the
/// topmost first, then starts the new ones. Returns whether anything
/// changed. `App` calls it.
pub fn apply(world: &mut World) -> bool {
    let Some(kinds) = world.get_resource::<StateKinds>() else {
        return false;
    };
    let kinds: Vec<_> = kinds.0.iter().map(|k| k.apply).collect();
    let mut any = false;
    for _ in 0..ROUNDS {
        let mut changed = false;
        for apply in &kinds {
            changed |= apply(world);
        }
        if !changed {
            break;
        }
        any = true;
    }
    any
}

fn apply_one<S: States>(world: &mut World) -> bool {
    match world.get_resource_mut::<NextState<S>>() {
        Some(mut next) if !next.changes.is_empty() => {
            // What entering or leaving asks for comes after the rest.
            let mut changes = std::mem::take(&mut next.changes);
            let first = changes.remove(0);
            next.changes = changes;
            change(world, first)
        }
        _ => false,
    }
}

fn change<S: States>(world: &mut World, change: Change<S>) -> bool {
    let old = world.get_resource::<State<S>>();
    let old = old.map_or(Vec::new(), |s| s.stack.clone());
    let mut new = old.clone();
    let mut again = None;
    match change {
        Change::Set(state, restart) => {
            if restart && old.contains(&state) {
                again = Some(state.clone());
            }
            new = vec![state];
        }
        Change::Push(state) => {
            if !new.contains(&state) {
                new.push(state);
            }
        }
        Change::Pop(state) => {
            let at = match state {
                Some(state) => new.iter().position(|s| *s == state),
                None => new.len().checked_sub(1),
            };
            if let Some(at) = at.filter(|at| *at > 0) {
                new.truncate(at);
            }
        }
    }
    if new == old && again.is_none() {
        // Counts as a round, so the changes behind it come next.
        let next = world.get_resource::<NextState<S>>();
        return next.is_some_and(|n| !n.changes.is_empty());
    }
    let stays = |s: &S| again.as_ref() != Some(s) && old.contains(s) && new.contains(s);
    for state in old.iter().rev().filter(|s| !stays(s)) {
        let _ = world.try_run_schedule(OnExit(state.clone()));
        end(world, state);
    }
    world.insert_resource(State { stack: new.clone() });
    let names = |list: &[S]| list.iter().map(S::name).collect();
    if world.contains_resource::<Messages<StateChanged>>() {
        world.write_message(StateChanged {
            kind: kind_name::<S>().to_owned(),
            from: names(&old),
            to: names(&new),
        });
    }
    for state in new.iter().filter(|s| !stays(s)) {
        let _ = world.try_run_schedule(OnEnter(state.clone()));
    }
    true
}

/// Despawns what is only in `state`, in a stable order.
fn end<S: States>(world: &mut World, state: &S) {
    let mut all = world.query::<(Entity, &OnlyIn)>();
    let mut gone: Vec<Entity> = all
        .iter(world)
        .filter(|(_, only)| only.is(state))
        .map(|(e, _)| e)
        .collect();
    gone.sort_by_key(|e| e.index());
    for entity in gone {
        // Its parent may have taken it along.
        if let Ok(entity) = world.get_entity_mut(entity) {
            entity.despawn();
        }
    }
}
