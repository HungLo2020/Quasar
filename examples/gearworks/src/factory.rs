//! Factories: machines that work whether or not their entities are there,
//! seen, or awake.
//!
//! A [`Factory`] holds all machines of a level, and works them in every
//! tick. An entity with a [`Machine`] is what one of them looks like: it may
//! sleep with its part of the world, and the machine goes on. Kinds and
//! recipes are in a readable file.
//!
//! ```no_run
//! use gearworks::factory::*;
//! use quasar::prelude::*;
//!
//! let mut app = App::new();
//! app.add_plugins(MachinesPlugin);
//! app.world_mut().spawn(Factory::new("machines.json"));
//! app.world_mut().spawn((Machine::new("drill"), Transform::from_xyz(4.0, 0.0, 2.0)));
//! app.add_systems(FixedTick, |factories: Query<&Factory>, drills: Query<&InFactory>| {
//!     for (factory, drill) in factories.iter().zip(&drills) {
//!         println!("{} ore", factory.has(drill.0, "ore"));
//!     }
//! });
//! ```
pub use crate::machines::{
    BeltId, BeltKind, Doing, MachineError, MachineId, MachineKind, MachineRules, Machines, Power,
    Recipe,
};
use quasar::components::Resting;
use quasar::ecs::ids::GameUuid;
use quasar::ecs::query::Allow;
use quasar::prelude::*;
use quasar::runtime::{PreTick, Role};
use quasar::systems::saves::Sleepers;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// All machines of a level. It is a [`Machines`], with all that can be asked
/// of it and done to it.
#[derive(Component, Clone, Debug, Serialize, Deserialize)]
#[require(InLevel)]
#[serde(default)]
pub struct Factory {
    /// A `.json` in the asset folder with recipes and kinds of machines.
    /// Empty has only what code gives it with [`Machines::set_rules`].
    pub rules: String,
    /// How many ticks it still has to catch up with. Add to it for the time
    /// that nobody played.
    pub behind: u64,
    /// How much may happen in a tick while it catches up.
    pub hurry: u32,
    #[serde(skip_serializing_if = "Machines::is_empty")]
    machines: Machines,
}

impl Default for Factory {
    fn default() -> Self {
        Self {
            rules: String::new(),
            behind: 0,
            hurry: 20_000,
            machines: Machines::default(),
        }
    }
}

impl Factory {
    pub fn new(rules: impl Into<String>) -> Self {
        Self {
            rules: rules.into(),
            ..Self::default()
        }
    }

    /// One whose rules are made in code.
    pub fn with_rules(rules: &MachineRules) -> Result<Self, MachineError> {
        Ok(Self {
            machines: Machines::new(rules)?,
            ..Self::default()
        })
    }
}

impl Deref for Factory {
    type Target = Machines;
    fn deref(&self) -> &Machines {
        &self.machines
    }
}

impl DerefMut for Factory {
    fn deref_mut(&mut self) -> &mut Machines {
        &mut self.machines
    }
}

/// A machine of the [`Factory`] in the same level. Despawn it, and the
/// machine is gone too. [`InFactory`] and [`MachineState`] come by
/// themselves.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(InLevel, MachineState)]
#[serde(default)]
pub struct Machine {
    /// What it is in the factory's rules. It stays that.
    pub kind: String,
    /// The only one of its recipes that it may do.
    pub recipe: Option<String>,
    pub off: bool,
}

impl Machine {
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            ..Self::default()
        }
    }

    pub fn with_recipe(mut self, recipe: impl Into<String>) -> Self {
        self.recipe = Some(recipe.into());
        self
    }
}

/// Which machine of the [`Factory`] this entity is.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[component(immutable)]
pub struct InFactory(pub MachineId);

/// What a [`Machine`] does, for its looks, its sound and what it says about
/// itself.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MachineState {
    pub doing: Doing,
    /// How far it is with what it does, from 0 to 1.
    pub progress: f32,
    /// How fast it works with the power there is: 1 is all it can.
    pub speed: f32,
    /// How often it has done a recipe.
    pub done: u64,
}

/// What a new [`Machine`] is connected to, by the `Name`s of others in its
/// level: for scene files. It goes once that is done. In code there is
/// [`Machines::belt`], [`Machines::wire`] and [`Machines::pipe`].
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Connects {
    /// Belts from here.
    pub belts: Vec<BeltTo>,
    pub wires: Vec<String>,
    pub pipes: Vec<PipeTo>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BeltTo {
    pub to: String,
    #[serde(flatten)]
    pub belt: BeltKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipeTo {
    pub to: String,
    /// What flows in it.
    pub item: String,
    /// How much fits into it.
    #[serde(default = "pipe_room")]
    pub room: u32,
}

fn pipe_room() -> u32 {
    100
}

/// When factories work, in `PreTick`.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MachineSystems;

/// Runs [`Factory`].
pub struct MachinesPlugin;

impl Plugin for MachinesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AssetRoot>()
            .init_resource::<RuleFiles>()
            .init_resource::<TypeRegistry>()
            .add_observer(goes)
            .add_systems(
                PreTick,
                (read, place, connect, work, show)
                    .chain()
                    .in_set(MachineSystems),
            );
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Factory>()
            .with_default::<Factory>()
            .register_component::<Machine>()
            .with_default::<Machine>()
            .register_component::<InFactory>()
            .register_component::<Connects>()
            .with_default::<Connects>();
    }
}

/// A file of rules, as it was when it was read.
struct RuleFile {
    looked: Instant,
    text: String,
    rules: Option<Arc<MachineRules>>,
}

/// The files of rules, and which rules a factory has of them.
#[derive(Resource, Default)]
struct RuleFiles {
    files: HashMap<String, RuleFile>,
    known: HashMap<Entity, Arc<MachineRules>>,
}

/// The rules in a file, which is looked at again every second.
fn rules_of<'a>(
    files: &'a mut HashMap<String, RuleFile>,
    root: &Path,
    name: &str,
) -> Option<&'a Arc<MachineRules>> {
    let old = files.get(name);
    if old.is_none_or(|f| f.looked.elapsed() >= Duration::from_secs(1)) {
        let read = std::fs::read_to_string(root.join(name));
        let text = read.unwrap_or_else(|e| e.to_string());
        let same = old.is_some_and(|f| f.text == text);
        let mut rules = old.and_then(|f| f.rules.clone());
        if !same {
            match MachineRules::from_json(&text) {
                Ok(new) => rules = Some(Arc::new(new)),
                Err(e) => eprintln!("machines {name}: {e}: {text:.80}"),
            }
        }
        let looked = Instant::now();
        let file = RuleFile {
            looked,
            text,
            rules,
        };
        files.insert(name.to_owned(), file);
    }
    files.get(name)?.rules.as_ref()
}

type Anywhere = Allow<Resting>;

/// Whether somebody else runs the game.
fn is_guest(role: Option<Res<Role>>) -> bool {
    role.is_some_and(|r| !r.is_server())
}

fn goes(
    gone: On<Remove<InFactory>>,
    asleep: Option<Res<Sleepers>>,
    machines: Query<(&InFactory, &InLevel, Option<&GameUuid>), Anywhere>,
    mut factories: Query<(&mut Factory, &InLevel), Anywhere>,
) {
    let Ok((machine, level, id)) = machines.get(gone.entity) else {
        return;
    };
    // One that only falls asleep works on.
    if asleep.zip(id).is_some_and(|(all, id)| all.is_asleep(*id)) {
        return;
    }
    if let Some((mut factory, _)) = factories.iter_mut().find(|(_, l)| *l == level) {
        factory.remove(machine.0);
    }
}

fn read(
    root: Res<AssetRoot>,
    role: Option<Res<Role>>,
    mut rules: ResMut<RuleFiles>,
    mut factories: Query<(Entity, &mut Factory), Anywhere>,
) {
    if is_guest(role) {
        return;
    }
    let RuleFiles { files, known } = &mut *rules;
    known.retain(|e, _| factories.contains(*e));
    for (entity, mut factory) in &mut factories {
        if factory.rules.is_empty() {
            continue;
        }
        let Some(new) = rules_of(files, &root.0, &factory.rules) else {
            continue;
        };
        // Another factory may be on the entity by now, after loading.
        let same = known.get(&entity).is_some_and(|old| Arc::ptr_eq(old, new));
        if !same || factory.is_added() {
            if let Err(e) = factory.set_rules(new) {
                eprintln!("{e}");
            }
            known.insert(entity, new.clone());
        }
    }
}

type New<'a> = (Entity, &'a Machine, &'a InLevel, Option<&'a InFactory>);

type Unplaced = (Or<(Changed<Machine>, Without<InFactory>)>, Anywhere);

/// Adds new machines, and tells the others what is wanted of them.
fn place(
    role: Option<Res<Role>>,
    mut told: Local<HashMap<Entity, String>>,
    machines: Query<New, Unplaced>,
    mut factories: Query<(&mut Factory, &InLevel), Anywhere>,
    mut commands: Commands,
) {
    if is_guest(role) || machines.is_empty() {
        return;
    }
    let mut machines: Vec<_> = machines.iter().collect();
    machines.sort_by_key(|m| m.0);
    for (entity, machine, level, known) in machines {
        let Some((mut factory, _)) = factories.iter_mut().find(|(_, l)| *l == level) else {
            continue;
        };
        if factory.rules().machines.is_empty() {
            // They are not read yet.
            continue;
        }
        let id = match known {
            Some(known) => Ok(known.0),
            None => factory.add(&machine.kind),
        };
        let done = id.and_then(|id| {
            if known.is_none() {
                commands.entity(entity).insert(InFactory(id));
            }
            factory.set_on(id, !machine.off);
            factory.set_recipe(id, machine.recipe.as_deref())
        });
        match done {
            Ok(()) => {
                told.remove(&entity);
            }
            Err(e) => {
                let text = format!("machine '{}': {e}", machine.kind);
                if told.get(&entity) != Some(&text) {
                    eprintln!("{text}");
                    told.insert(entity, text);
                }
            }
        }
    }
}

fn connect(
    new: Query<(Entity, &Connects, &InFactory, &InLevel), Anywhere>,
    names: Query<(&Name, &InFactory, &InLevel), Anywhere>,
    mut factories: Query<(&mut Factory, &InLevel), Anywhere>,
    mut commands: Commands,
) {
    if new.is_empty() {
        return;
    }
    let mut all: HashMap<(InLevel, &str), MachineId> = HashMap::new();
    for (name, id, level) in &names {
        all.insert((*level, name.as_str()), id.0);
    }
    let mut new: Vec<_> = new.iter().collect();
    new.sort_by_key(|n| n.0);
    for (entity, connects, id, level) in new {
        let find = |name: &String| all.get(&(*level, name.as_str())).copied();
        let ends = connects.belts.iter().map(|b| &b.to);
        let ends = ends.chain(&connects.wires);
        let mut ends = ends.chain(connects.pipes.iter().map(|p| &p.to));
        // Until all of them are there.
        if !ends.all(|name| find(name).is_some()) {
            continue;
        }
        let Some((mut factory, _)) = factories.iter_mut().find(|(_, l)| *l == level) else {
            continue;
        };
        let mut problems = Vec::new();
        for b in &connects.belts {
            let to = find(&b.to).expect("looked above");
            problems.extend(factory.belt(id.0, to, b.belt.clone()).err());
        }
        for name in &connects.wires {
            let to = find(name).expect("looked above");
            problems.extend(factory.wire(id.0, to).err());
        }
        for p in &connects.pipes {
            let to = find(&p.to).expect("looked above");
            problems.extend(factory.pipe(id.0, to, &p.item, p.room).err());
        }
        for problem in problems {
            eprintln!("connecting a machine: {problem}");
        }
        commands.entity(entity).remove::<Connects>();
    }
}

fn work(role: Option<Res<Role>>, mut factories: Query<&mut Factory, Anywhere>) {
    if is_guest(role) {
        return;
    }
    for mut factory in &mut factories {
        let factory = &mut *factory;
        if factory.behind > 0 {
            let hurry = u64::from(factory.hurry.max(1));
            factory.behind = factory.machines.run(factory.behind + 1, hurry);
        } else {
            factory.machines.tick();
        }
    }
}

fn show(
    factories: Query<(&Factory, &InLevel)>,
    mut machines: Query<(&InFactory, &InLevel, &mut MachineState)>,
) {
    let factories: HashMap<InLevel, &Factory> = factories.iter().map(|(f, l)| (*l, f)).collect();
    for (id, level, mut state) in &mut machines {
        let Some(factory) = factories.get(level) else {
            continue;
        };
        let doing = factory.doing(id.0);
        let new = MachineState {
            doing,
            progress: factory.progress(id.0),
            speed: match doing {
                Doing::Working => factory.speed(id.0),
                _ => 0.0,
            },
            done: factory.done(id.0),
        };
        state.set_if_neq(new);
    }
}
