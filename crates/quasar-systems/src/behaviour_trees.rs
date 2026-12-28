//! Behaviour trees: [`BehaviourTreePlugin`] runs the files that
//! [`BehaviourTree`]s name, with the actions and facts of the game.
//!
//! An action or a fact is a type with its fields and a system that is told for
//! whom it acts, much like a
//! [behaviour](quasar_components::behaviour):
//!
//! ```
//! use quasar_components::{BehaviourTree, ComponentsPlugin, Transform};
//! use quasar_ecs::prelude::*;
//! use quasar_runtime::App;
//! use quasar_systems::behaviour_trees::{
//!     Act, Fact, BehaviourTreeAppExt, BehaviourTreePlugin, Outcome,
//! };
//! use serde::{Deserialize, Serialize};
//!
//! /// Goes to a place along x.
//! #[derive(Default, Serialize, Deserialize)]
//! #[serde(default)]
//! struct Walk { to: f32 }
//!
//! fn walk(In(walk): In<Act<Walk>>, mut all: Query<&mut Transform>) -> Outcome {
//!     let Ok(mut place) = all.get_mut(walk.me) else { return Outcome::Failed };
//!     let x = &mut place.translation.x;
//!     *x += (walk.to - *x).clamp(-walk.step.delta, walk.step.delta);
//!     if *x == walk.to { Outcome::Done } else { Outcome::Running }
//! }
//!
//! /// How far along x it is.
//! #[derive(Default, Serialize, Deserialize)]
//! struct Far;
//!
//! fn far(In(far): In<Fact<Far>>, all: Query<&Transform>) -> f32 {
//!     all.get(far.me).map_or(0.0, |place| place.translation.x)
//! }
//!
//! # let folder = std::env::temp_dir().join("quasar-tree-example");
//! # std::fs::create_dir_all(&folder)?;
//! # std::fs::write(folder.join("walker.tree.json"),
//! #     r#"{"kind": "do", "action": {"Walk": {"to": 1}}}"#)?;
//! let mut app = App::new();
//! app.add_plugins((ComponentsPlugin, BehaviourTreePlugin))
//!     .add_action::<Walk, _, _>(walk)
//!     .add_fact::<Far, _, _>(far);
//! # app.insert_resource(quasar_components::AssetRoot::folder(&folder));
//! app.world_mut().spawn((Transform::default(), BehaviourTree::new("walker.tree.json")));
//! app.run_ticks(90);
//! # let mut all = app.world_mut().query_filtered::<&Transform, With<BehaviourTree>>();
//! # assert_eq!(all.single(app.world()).unwrap().translation.x, 1.0);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # The rules
//!
//! * Deciding is a behaviour: entities do it one after the other, in the order
//!   of their turns. What an action does with `Commands` has happened before
//!   the next one begins.
//! * An action that something else takes over from is stopped, with the system
//!   given to [`on_stop`](BehaviourTreeAppExt::on_stop). One that ended isn't.
//! * When a file changes, everyone who uses it stops and starts at the top.
//! * What everyone is doing is in [`BehaviourTreeState`], which is saved.
use crate::files::text;
use quasar_assets::{AssetCache, AssetFiles};
use quasar_components::behaviour::{BehaviourAppExt, Dice, Turn};
use quasar_components::{AssetRoot, BehaviourTree};
pub use quasar_decide::{Memory, NodeInfo, Outcome, Status, Step};
use quasar_decide::{Mind, Node, Tree};
use quasar_ecs::prelude::*;
use quasar_ecs::system::{BoxedSystem, IntoSystem, RunSystemError};
use quasar_reflect::{TypeRegistry, short_name};
use quasar_runtime::{App, Clock, Plugin};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::any::{Any, TypeId};
use std::ops::Deref;
use std::sync::Arc;

/// What the files of trees end with.
pub const SUFFIX: &str = ".tree.json";

/// Runs [`BehaviourTree`]s.
pub struct BehaviourTreePlugin;

impl Plugin for BehaviourTreePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AssetRoot>()
            .init_resource::<BehaviourTrees>()
            .init_resource::<TypeRegistry>()
            .add_behaviour::<BehaviourTree, _>(decide);
        let world = app.world_mut();
        world
            .resource_mut::<TypeRegistry>()
            .register_component::<BehaviourTreeState>();
        world.register_required_components::<BehaviourTree, BehaviourTreeState>();
    }
}

/// What an entity with a [`BehaviourTree`] is doing.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BehaviourTreeState {
    memory: Memory,
    /// What it is about.
    #[serde(skip)]
    tree: Option<Arc<GameTree>>,
}

impl BehaviourTreeState {
    /// The names of the actions that run.
    pub fn running(&self) -> impl Iterator<Item = &str> {
        let tree = self.tree.iter();
        tree.flat_map(|t| t.running(&self.memory).map(|call| &*call.name))
    }

    /// Every node of the tree with how it stood in the last tick, and for a
    /// choice its score.
    pub fn nodes(&self) -> impl Iterator<Item = (NodeInfo<'_, Call>, Status, Option<f32>)> {
        self.tree.iter().flat_map(|tree| {
            tree.nodes().map(|node| {
                let status = self.memory.status(node.number);
                let is_choice = node.kind == "choice";
                let score = self.memory.score(node.number).filter(|_| is_choice);
                (node, status, score)
            })
        })
    }

    /// For [`Memory::status`].
    pub fn memory(&self) -> &Memory {
        &self.memory
    }
}

type GameTree = Tree<Call, Call>;
type Data = Arc<dyn Any + Send + Sync>;

/// An action or a fact as a tree has it.
#[derive(Clone)]
pub struct Call {
    /// The name of its type.
    pub name: Arc<str>,
    index: usize,
    data: Data,
}

impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

/// What the system of the action `T` gets. The fields of `T` can be read from it.
pub struct Act<T> {
    /// Who does it.
    pub me: Entity,
    pub step: Step,
    action: Arc<T>,
}
impl<T> Deref for Act<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.action
    }
}

/// What the system of the fact `T` gets. The fields of `T` can be read from it.
pub struct Fact<T> {
    /// Whom it is about.
    pub me: Entity,
    fact: Arc<T>,
}
impl<T> Deref for Fact<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.fact
    }
}

/// What the system of a fact returns: a number, or whether it is so.
pub trait Amount {
    fn amount(self) -> f32;
}
impl Amount for f32 {
    fn amount(self) -> f32 {
        self
    }
}
impl Amount for bool {
    fn amount(self) -> f32 {
        f32::from(u8::from(self))
    }
}

/// Adds actions and facts to a game.
pub trait BehaviourTreeAppExt {
    /// Trees can do `T`, by the name of the type. The system returns an
    /// [`Outcome`], a `bool` for whether it could be done, or nothing.
    ///
    /// # Panics
    ///
    /// When there is an action of that name already.
    fn add_action<T, O, M>(
        &mut self,
        act: impl IntoSystem<In<Act<T>>, O, M, System: Send + Sync + 'static>,
    ) -> &mut Self
    where
        T: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
        O: Into<Outcome> + 'static;

    /// Runs when `T` is stopped before it ended. Add the action first.
    fn on_stop<T, M>(
        &mut self,
        stop: impl IntoSystem<In<Act<T>>, (), M, System: Send + Sync + 'static>,
    ) -> &mut Self
    where
        T: Send + Sync + 'static;

    /// Trees can ask for `T`, by the name of the type. The system returns a
    /// number, or a `bool`.
    ///
    /// # Panics
    ///
    /// When there is a fact of that name already.
    fn add_fact<T, O, M>(
        &mut self,
        ask: impl IntoSystem<In<Fact<T>>, O, M, System: Send + Sync + 'static>,
    ) -> &mut Self
    where
        T: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
        O: Amount + 'static;
}

type Run<I, O> = Box<dyn FnMut(&mut World, Entity, &Data, I) -> O + Send + Sync>;

/// A registered type.
struct Known<R> {
    name: Arc<str>,
    id: TypeId,
    default: Value,
    read: fn(&Value) -> Result<Data, String>,
    run: R,
}

struct Action {
    act: Run<Step, Outcome>,
    stop: Option<Run<Step, ()>>,
}

/// The actions and facts of a game, and the trees that were read (a resource).
#[derive(Resource, Default)]
pub struct BehaviourTrees {
    actions: Vec<Known<Action>>,
    facts: Vec<Known<Run<(), f32>>>,
    files: AssetCache<Arc<GameTree>>,
}

impl BehaviourTrees {
    /// The names of all actions, with the fields that they have by default.
    pub fn actions(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.actions.iter().map(|a| (&*a.name, &a.default))
    }

    /// The names of all facts, with the fields that they have by default.
    pub fn facts(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.facts.iter().map(|f| (&*f.name, &f.default))
    }

    /// Why files could not be used, by file.
    pub fn problems(&self) -> impl Iterator<Item = (&str, &str)> {
        self.files.problems()
    }

    /// Reads the text of a file, to find mistakes in it.
    pub fn check(&self, json: &str) -> Result<(), String> {
        read(&self.actions, &self.facts, json).map(|_| ())
    }
}

/// A tree as it is in a file, before the names of actions and facts are looked up.
pub type WrittenNode = Node<Written, Written>;

/// An action or a fact in a file: `"Patrol"` or `{"Chase": {"speed": 4}}`.
#[derive(Deserialize)]
#[serde(untagged, expecting = "expected a name, or {name: its fields}")]
pub enum Written {
    Name(String),
    Fields(Map<String, Value>),
}

fn read(
    actions: &[Known<Action>],
    facts: &[Known<Run<(), f32>>],
    json: &str,
) -> Result<GameTree, String> {
    let node: WrittenNode = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let node = node.try_map(&mut |action| find(actions, "action", action), &mut |fact| {
        find(facts, "fact", fact)
    })?;
    Tree::new(node).map_err(|e| e.to_string())
}

fn find<R>(all: &[Known<R>], what: &str, written: Written) -> Result<Call, String> {
    let (name, fields) = match written {
        Written::Name(name) => (name, json!({})),
        Written::Fields(map) if map.len() == 1 => map.into_iter().next().expect("it has one"),
        Written::Fields(_) => return Err(format!("a node has one {what}, as {{name: fields}}")),
    };
    let Some(index) = all.iter().position(|known| *known.name == *name) else {
        let names: Vec<_> = all.iter().map(|known| &*known.name).collect();
        return Err(match names.as_slice() {
            [] => format!("the game has no {what} '{name}', and no others"),
            names => format!(
                "the game has no {what} '{name}'; it has {}",
                names.join(", ")
            ),
        });
    };
    let known = &all[index];
    Ok(Call {
        name: known.name.clone(),
        index,
        data: (known.read)(&fields).map_err(|e| format!("{what} {name}: {e}"))?,
    })
}

fn read_as<T: DeserializeOwned + Send + Sync + 'static>(value: &Value) -> Result<Data, String> {
    let read = serde_json::from_value::<T>(value.clone());
    // A type without fields is `null` to serde.
    let read = read.or_else(|e| match value {
        Value::Object(map) if map.is_empty() => serde_json::from_value(Value::Null).map_err(|_| e),
        _ => Err(e),
    });
    Ok(Arc::new(read.map_err(|e| e.to_string())?))
}

fn known<T, R>(all: &[Known<R>], what: &str, run: R) -> Known<R>
where
    T: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
{
    let name = short_name(std::any::type_name::<T>());
    assert!(
        all.iter().all(|known| *known.name != *name),
        "there are two {what}s called {name}"
    );
    let default = serde_json::to_value(T::default()).unwrap_or_default();
    Known {
        name: name.into(),
        id: TypeId::of::<T>(),
        default: if default.is_null() {
            json!({})
        } else {
            default
        },
        read: read_as::<T>,
        run,
    }
}

/// A function that runs `system` with what `input` makes.
fn runs<T, I, N, O>(
    app: &mut App,
    mut system: BoxedSystem<In<N>, O>,
    input: fn(Entity, Arc<T>, I) -> N,
    skipped: fn() -> O,
) -> Run<I, O>
where
    T: Send + Sync + 'static,
    I: 'static,
    N: 'static,
    O: 'static,
{
    system.initialize(app.world_mut());
    Box::new(move |world, me, data, more| {
        let data = data.clone().downcast::<T>().expect("it was read as one");
        match system.run(input(me, data, more), world) {
            Ok(outcome) => outcome,
            // Something that it needs isn't there.
            Err(RunSystemError::Skipped(_)) => skipped(),
            Err(RunSystemError::Failed(error)) => panic!("{}: {error}", system.name()),
        }
    })
}

fn act<T>(me: Entity, action: Arc<T>, step: Step) -> Act<T> {
    Act { me, step, action }
}

impl BehaviourTreeAppExt for App {
    fn add_action<T, O, M>(
        &mut self,
        system: impl IntoSystem<In<Act<T>>, O, M, System: Send + Sync + 'static>,
    ) -> &mut Self
    where
        T: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
        O: Into<Outcome> + 'static,
    {
        let system = Box::new(IntoSystem::into_system(system.map(Into::into)));
        let run = Action {
            act: runs(self, system, act::<T>, || Outcome::Failed),
            stop: None,
        };
        let mut trees = self.world_mut().get_resource_or_init::<BehaviourTrees>();
        let action = known::<T, _>(&trees.actions, "action", run);
        trees.actions.push(action);
        self
    }

    fn on_stop<T, M>(
        &mut self,
        system: impl IntoSystem<In<Act<T>>, (), M, System: Send + Sync + 'static>,
    ) -> &mut Self
    where
        T: Send + Sync + 'static,
    {
        let system = Box::new(IntoSystem::into_system(system));
        let stop = runs(self, system, act::<T>, || ());
        let mut trees = self.world_mut().get_resource_or_init::<BehaviourTrees>();
        let mut actions = trees.actions.iter_mut();
        let action = actions.find(|known| known.id == TypeId::of::<T>());
        let Some(action) = action else {
            panic!(
                "{} is stopped, but that isn't an action yet",
                std::any::type_name::<T>()
            );
        };
        action.run.stop = Some(stop);
        self
    }

    fn add_fact<T, O, M>(
        &mut self,
        system: impl IntoSystem<In<Fact<T>>, O, M, System: Send + Sync + 'static>,
    ) -> &mut Self
    where
        T: Default + Serialize + DeserializeOwned + Send + Sync + 'static,
        O: Amount + 'static,
    {
        let system = Box::new(IntoSystem::into_system(system.map(Amount::amount)));
        let run = runs(
            self,
            system,
            |me, fact: Arc<T>, ()| Fact { me, fact },
            || 0.0,
        );
        let mut trees = self.world_mut().get_resource_or_init::<BehaviourTrees>();
        let fact = known::<T, _>(&trees.facts, "fact", run);
        trees.facts.push(fact);
        self
    }
}

/// One entity and the world, as a tree sees them.
struct Someone<'a> {
    world: &'a mut World,
    trees: &'a mut BehaviourTrees,
    me: Entity,
}

impl Mind<Call, Call> for Someone<'_> {
    fn act(&mut self, action: &Call, step: Step) -> Outcome {
        let run = &mut self.trees.actions[action.index].run;
        (run.act)(self.world, self.me, &action.data, step)
    }
    fn stop(&mut self, action: &Call) {
        if let Some(stop) = &mut self.trees.actions[action.index].run.stop {
            let step = Step {
                is_new: false,
                seconds: 0.0,
                delta: 0.0,
            };
            stop(self.world, self.me, &action.data, step);
        }
    }
    fn measure(&mut self, fact: &Call) -> f32 {
        (self.trees.facts[fact.index].run)(self.world, self.me, &fact.data, ())
    }
    fn chance(&mut self) -> f32 {
        let dice = self.world.get_mut::<Dice>(self.me);
        dice.map_or(0.0, |mut dice| dice.range_f32(0.0..1.0))
    }
}

/// The turn of one entity.
fn decide(In(me): In<Entity>, world: &mut World) {
    let Some(component) = world.get::<BehaviourTree>(me) else {
        return;
    };
    let (tick, step) = {
        let clock = world.resource::<Clock>();
        (clock.tick(), clock.step_duration().as_secs_f32())
    };
    let every = u64::from(component.every_ticks.max(1));
    let turn = world.get::<Turn>(me).map_or(0, |turn| turn.0);
    if !(tick + turn).is_multiple_of(every) {
        return;
    }
    let component = component.clone();
    let Some(mut state) = world.get_mut::<BehaviourTreeState>(me) else {
        return;
    };
    let mut state = std::mem::take(&mut *state);
    let mut trees = std::mem::take(&mut *world.resource_mut::<BehaviourTrees>());
    let files = world.resource::<AssetRoot>().0.clone();
    let tree = trees.tree(&files, &component.file);
    let is_other = match (&state.tree, &tree) {
        (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
        (old, _) => old.is_some(),
    };
    let mut someone = Someone {
        world,
        trees: &mut trees,
        me,
    };
    if is_other && let Some(old) = &state.tree {
        old.stop(&mut state.memory, &mut someone);
        state.memory = Memory::default();
    }
    if let Some(tree) = &tree {
        tree.tick(&mut state.memory, &mut someone, step * every as f32);
    }
    state.tree = tree;
    // An action may have added others, or taken the entity away.
    let mut now = world.resource_mut::<BehaviourTrees>();
    trees.actions.append(&mut now.actions);
    trees.facts.append(&mut now.facts);
    *now = trees;
    if let Some(mut now) = world.get_mut::<BehaviourTreeState>(me) {
        *now = state;
    }
}

impl BehaviourTrees {
    fn tree(&mut self, files: &AssetFiles, name: &str) -> Option<Arc<GameTree>> {
        if name.is_empty() {
            return None;
        }
        let (actions, facts) = (&self.actions, &self.facts);
        let read = |_: &AssetFiles, json: &str| read(actions, facts, json).map(Arc::new);
        text(&mut self.files, files, name, "behaviour trees", read).cloned()
    }
}
