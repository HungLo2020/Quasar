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
use std::any::{TypeId, type_name};
use std::collections::HashMap;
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
    let label = kind(type_name::<L>());
    label == kind(type_name::<OnEnter<Any>>()) || label == kind(type_name::<OnExit<Any>>())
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
/// two kinds of state have the name. If two kinds are called `Screen`, the
/// module goes in front: `"menus::Screen::Playing"`.
///
/// A name that fits states of several kinds ends with none of them. When one
/// of them ends, the error output says so.
#[derive(Component, Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OnlyIn(pub String);

impl OnlyIn {
    /// Only for as long as the game is in `state`. Holds the whole path of
    /// the enum, so that no other kind of state is meant.
    pub fn state<S: States>(state: S) -> Self {
        Self(format!("{}::{}", type_name::<S>(), state.name()))
    }
}

/// The game went to another state (a message, for tools and logs).
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct StateChanged {
    /// The name of the enum, as [`StateKinds::name_of`] has it.
    pub kind: String,
    /// The names of the states before, the lowest first.
    pub from: Vec<String>,
    pub to: Vec<String>,
}

/// The name of a type without its modules.
fn short(path: &str) -> &str {
    let end = path.find('<').unwrap_or(path.len());
    path[..end].rfind("::").map_or(path, |at| &path[at + 2..])
}

/// What stands before the name of a state: `Screen` in `Screen::Playing`,
/// nothing in `Playing`. `None` if another state is meant.
fn kind_in<'a>(written: &'a str, state: &str) -> Option<&'a str> {
    let kind = written.strip_suffix(state)?;
    if kind.is_empty() {
        return Some(kind);
    }
    kind.strip_suffix("::").filter(|kind| !kind.is_empty())
}

/// How well a written kind fits the path of an enum.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    No,
    /// The last parts of the path, or nothing at all.
    Part,
    Whole,
}

fn fit(path: &str, kind: &str) -> Fit {
    match path.strip_suffix(kind) {
        Some("") => Fit::Whole,
        Some(before) if kind.is_empty() || before.ends_with("::") => Fit::Part,
        _ => Fit::No,
    }
}

/// One kind of state, for tools that don't know its type.
#[derive(Clone, Debug)]
pub struct StateKind {
    id: TypeId,
    /// The name of the enum.
    pub name: String,
    /// The name with the modules it is in: `my_game::menus::Screen`.
    pub path: String,
    /// The names of all its states. Empty when it can't tell.
    pub all: Vec<String>,
    now: fn(&World) -> Vec<String>,
    ask: fn(&mut World, &str, Ask) -> bool,
    apply: fn(&mut World) -> Did,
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

    /// Whether it may have a state called `state`, if `kind` was written
    /// before it.
    fn may_have(&self, world: &World, kind: &str, state: &str) -> bool {
        if self.all.is_empty() {
            // It can't tell, so a kind that was named is believed.
            return !kind.is_empty() || self.now(world).iter().any(|s| s == state);
        }
        self.all.iter().any(|s| s == state)
    }
}

/// The kinds of state a game has (a resource), in the order they were added.
#[derive(Resource, Clone, Debug, Default)]
pub struct StateKinds(Vec<StateKind>);

impl StateKinds {
    pub fn iter(&self) -> impl Iterator<Item = &StateKind> {
        self.0.iter()
    }

    /// The shortest name that means only this kind: [`StateKind::name`], or
    /// its path if another kind has the same name.
    pub fn name_of<'a>(&self, kind: &'a StateKind) -> &'a str {
        let same = |k: &StateKind| k.id != kind.id && k.name == kind.name;
        if self.0.iter().any(same) {
            &kind.path
        } else {
            &kind.name
        }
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
        name: short(type_name::<S>()).to_owned(),
        path: type_name::<S>().to_owned(),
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

/// Asks for a change by name, for tools: `"Paused"`, or `"Screen::Paused"`,
/// with modules in front if needed. An error if no state is called that, or
/// states of several kinds are.
pub fn ask(world: &mut World, name: &str, how: Ask) -> Result<(), String> {
    let kinds = world.get_resource::<StateKinds>().cloned();
    let kinds = kinds.unwrap_or_default();
    let mut best = Fit::Part;
    let mut found: Vec<(&StateKind, &String)> = Vec::new();
    for kind in kinds.iter() {
        for state in &kind.all {
            let fit = kind_in(name, state).map_or(Fit::No, |k| fit(&kind.path, k));
            if fit > best {
                found.clear();
                best = fit;
            }
            if fit == best {
                found.push((kind, state));
            }
        }
    }
    let full = |(kind, state): (&StateKind, &String)| format!("{}::{state}", kinds.name_of(kind));
    match found[..] {
        [] => {}
        [(kind, state)] => {
            (kind.ask)(world, state, how);
            return Ok(());
        }
        _ => {
            let found: Vec<_> = found.into_iter().map(full).collect();
            let found = found.join(", ");
            return Err(format!("several states are called \"{name}\": {found}"));
        }
    }
    let known: Vec<String> = kinds
        .iter()
        .flat_map(|k| k.all.iter().map(move |s| (k, s)))
        .map(full)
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
    let mut changed = false;
    for _ in 0..ROUNDS {
        let mut again = false;
        for apply in &kinds {
            let did = apply(world);
            changed |= did == Did::Changed;
            again |= did != Did::Nothing;
        }
        if !again {
            break;
        }
    }
    changed
}

/// What one round did for one kind of state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Did {
    Nothing,
    /// The game was in that state already, but more was asked for.
    Skipped,
    Changed,
}

fn apply_one<S: States>(world: &mut World) -> Did {
    match world.get_resource_mut::<NextState<S>>() {
        Some(mut next) if !next.changes.is_empty() => {
            // What entering or leaving asks for comes after the rest.
            let mut changes = std::mem::take(&mut next.changes);
            let first = changes.remove(0);
            next.changes = changes;
            change(world, first)
        }
        _ => Did::Nothing,
    }
}

fn change<S: States>(world: &mut World, change: Change<S>) -> Did {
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
        return match next.is_some_and(|n| !n.changes.is_empty()) {
            true => Did::Skipped,
            false => Did::Nothing,
        };
    }
    let stays = |s: &S| again.as_ref() != Some(s) && old.contains(s) && new.contains(s);
    for state in old.iter().rev().filter(|s| !stays(s)) {
        let _ = world.try_run_schedule(OnExit(state.clone()));
        end(world, state);
    }
    world.insert_resource(State { stack: new.clone() });
    let names = |list: &[S]| list.iter().map(S::name).collect();
    if world.contains_resource::<Messages<StateChanged>>() {
        let kinds = world.resource::<StateKinds>();
        let kind = kinds.iter().find(|k| k.id == TypeId::of::<S>());
        let kind = kind.map_or(type_name::<S>(), |k| kinds.name_of(k));
        world.write_message(StateChanged {
            kind: kind.to_owned(),
            from: names(&old),
            to: names(&new),
        });
    }
    for state in new.iter().filter(|s| !stays(s)) {
        let _ = world.try_run_schedule(OnEnter(state.clone()));
    }
    Did::Changed
}

/// Whether what an [`OnlyIn`] holds means the state `name` of `S`, and no
/// state of another kind.
fn means<S: States>(world: &World, written: &str, name: &str) -> bool {
    let Some(kind) = kind_in(written, name) else {
        return false;
    };
    let mine = fit(type_name::<S>(), kind);
    if mine == Fit::No {
        return false;
    }
    let kinds = world.resource::<StateKinds>();
    let others = kinds.iter().filter(|k| k.id != TypeId::of::<S>());
    let other = others
        .filter(|k| k.may_have(world, kind, name))
        .map(|k| (fit(&k.path, kind), k))
        .filter(|(fit, _)| *fit >= mine)
        .max_by_key(|(fit, _)| *fit);
    match other {
        None => true,
        Some((fit, _)) if fit > mine => false,
        Some((_, other)) => {
            let (mine, other) = (type_name::<S>(), &other.path);
            eprintln!(
                "OnlyIn \"{written}\" can mean {mine}::{name} and {other}::{name}, \
                 so its entities stay; write more of the path"
            );
            false
        }
    }
}

/// Despawns what is only in `state`, in a stable order.
fn end<S: States>(world: &mut World, state: &S) {
    let mut all = world.query::<(Entity, &OnlyIn)>();
    let world_now = &*world;
    let name = state.name();
    // Many entities have the same few names.
    let mut known: HashMap<&str, bool> = HashMap::new();
    let mut gone: Vec<Entity> = Vec::new();
    for (entity, OnlyIn(written)) in all.iter(world_now) {
        let means = known
            .entry(written)
            .or_insert_with(|| means::<S>(world_now, written, &name));
        if *means {
            gone.push(entity);
        }
    }
    gone.sort_by_key(|e| e.index());
    for entity in gone {
        // Its parent may have taken it along.
        if let Ok(entity) = world.get_entity_mut(entity) {
            entity.despawn();
        }
    }
}
