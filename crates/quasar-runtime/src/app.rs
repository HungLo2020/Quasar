//! The app builder and its frame loop.

use crate::clock::{Clock, FramePlanner, FrameTime, TimeSource};
use crate::input::Input as InputResource;
use quasar_ecs::message::{MessageRegistry, message_update_system};
use quasar_ecs::prelude::*;
use quasar_ecs::schedule::{
    InternedScheduleLabel, ScheduleConfigs, ScheduleLabel, SingleThreadedExecutor, SystemCondition,
};
use quasar_ecs::states;
use quasar_ecs::system::{ReadOnlySystem, RunSystemError, ScheduleSystem};
use quasar_input::FrameInput;
use std::any::{TypeId, type_name};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Runs once, before the first frame.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Startup;
/// Start of every frame: input, window and network receive.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Input;
/// Before each fixed tick.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct PreTick;
/// The fixed-rate simulation tick; runs zero or more times per frame.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FixedTick;
/// After each fixed tick.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct PostTick;
/// After `PostTick`, for engine bookkeeping (state hashing, journals).
/// Games normally use `PostTick`.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TickEnd;
/// Runs in place of `PreTick`/`FixedTick`/`PostTick` for each step of time
/// that passes while the [`Clock`] is frozen: the subset of work that must
/// keep going while the simulation stands still (connection upkeep, keep
/// alives, chunk sending). The tick counter does not advance.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrozenTick;
/// After every tick and every `FrozenTick`, when all else is done and the
/// game's state has changed: for looking at the whole world as it now is, to
/// save it.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct AfterTick;
/// Background work between ticks of a server loop ([`run_server`](crate::run_server)):
/// task queues, streaming, network handling. It runs repeatedly until the
/// [`TickDeadline`](crate::TickDeadline) while systems report more work
/// through [`BetweenTicksWork`](crate::BetweenTicksWork).
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct BetweenTicks;
/// Before every `Frame`, for engine bookkeeping its systems rely on
/// (where moving entities are drawn). Games normally use `Frame`.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct PreFrame;
/// Variable-rate work once per frame: cameras, UI, animation, audio.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Frame;
/// Copies what rendering needs out of the simulation into a render snapshot.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Extract;
/// Records and submits GPU work from the render snapshot.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Render;
/// Runs once when the app exits.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Shutdown;
/// Runs when the window (and its surface) is about to be destroyed, for
/// example when a mobile app is backgrounded. Release GPU surfaces here;
/// recreate them lazily once a new window is available.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Suspend;

/// Whether messages move on this frame: not until a tick ran since they last
/// did, so tick systems also see what was sent in a frame no tick was due in.
/// With no ticks for two steps (a frozen clock, a game without them) they
/// move on anyway.
fn messages_due(
    clock: Res<Clock>,
    time: Res<FrameTime>,
    mut tick: Local<u64>,
    mut waited: Local<Duration>,
) -> bool {
    *waited += time.delta;
    if clock.tick() == *tick && !clock.is_frozen() && *waited <= clock.tick_interval() * 2 {
        return false;
    }
    *tick = clock.tick();
    *waited = Duration::ZERO;
    true
}

/// The states that stopped the clock ([`App::pause_in`]).
#[derive(Resource, Default)]
struct Pauses(HashSet<(TypeId, String)>);

/// How a schedule runs its systems.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleMode {
    /// Non-conflicting systems run at the same time on the worker pool;
    /// explicit `.before`/`.after`/`.chain` constraints are respected.
    Parallel,
    /// Systems run one after another on one thread, in the exact order they
    /// were added (every `add_systems` call is chained after the previous
    /// one). Commands apply between systems in that order. Use it for parity
    /// simulations.
    Ordered,
    /// One thread, but order only follows explicit constraints.
    SingleThreaded,
}

/// Set used to chain systems added to an [`ScheduleMode::Ordered`] schedule.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
struct OrderedStep(InternedScheduleLabel, u32);

/// Exit requests (a resource). Any system may call [`AppExit::request`].
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct AppExit {
    code: Option<i32>,
    error: Option<String>,
}

impl AppExit {
    /// Asks the app to exit after this frame with `code` (0 for success).
    /// The first request wins.
    pub fn request(&mut self, code: i32) {
        self.code.get_or_insert(code);
    }

    /// Asks the app to exit with code 1 because of `error` (unless an exit
    /// was already requested). [`run_windowed`](crate::run_windowed) returns
    /// the error, [`run_headless`](crate::run_headless) and
    /// [`run_server`](crate::run_server) print it; a host with a loop of its
    /// own reads it with [`App::exit_error`].
    pub fn fail(&mut self, error: impl std::fmt::Display) {
        if self.code.is_none() {
            self.code = Some(1);
            self.error = Some(error.to_string());
        }
    }

    /// The error passed to [`AppExit::fail`], if that ended the app.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The requested exit code.
    pub fn code(&self) -> Option<i32> {
        self.code
    }
}

/// The network role of an app (a resource), which `quasar-replicate` and
/// multiplayer games go by.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Role {
    /// A standalone game with no networking.
    #[default]
    Standalone,
    /// A client connected to a remote or local server.
    Client,
    /// A dedicated server (usually headless).
    Server,
    /// Server and client in one process (singleplayer, or a host that also
    /// plays), connected by an in-memory transport.
    Listen,
}

impl Role {
    /// Whether this app simulates authoritatively.
    pub fn is_server(self) -> bool {
        matches!(self, Role::Server | Role::Listen | Role::Standalone)
    }

    /// Whether this app presents to a local player.
    pub fn is_client(self) -> bool {
        matches!(self, Role::Client | Role::Listen | Role::Standalone)
    }
}

/// A unit of features. Plugins register resources, schedules and systems.
pub trait Plugin: Send + Sync + 'static {
    /// Adds the plugin's resources and systems.
    fn build(&self, app: &mut App);

    /// Called once after every plugin was built, before the first frame.
    fn finish(&self, _app: &mut App) {}

    /// The name for [`App::has_plugin`].
    fn name(&self) -> &str {
        type_name::<Self>()
    }

    /// Whether adding a plugin of this type with the same name again does
    /// nothing.
    fn is_unique(&self) -> bool {
        true
    }
}

impl<F: Fn(&mut App) + Send + Sync + 'static> Plugin for F {
    fn build(&self, app: &mut App) {
        self(app)
    }

    // Two function pointers, or two closures that captured something, may do
    // different things although they have the same type.
    fn is_unique(&self) -> bool {
        size_of::<F>() == 0
    }
}

/// A group of plugins added together.
pub trait Plugins<Marker> {
    /// Adds every plugin of the group.
    fn add_to(self, app: &mut App);
}

#[doc(hidden)]
pub struct PluginMarker;

impl<P: Plugin> Plugins<PluginMarker> for P {
    fn add_to(self, app: &mut App) {
        app.add_plugin(self);
    }
}

macro_rules! plugin_tuples {
    ($($p:ident),+) => {
        impl<$($p: Plugin),+> Plugins<(PluginMarker, $($p),+)> for ($($p,)+) {
            #[allow(non_snake_case)]
            fn add_to(self, app: &mut App) {
                let ($($p,)+) = self;
                $(app.add_plugin($p);)+
            }
        }
    };
}
plugin_tuples!(A);
plugin_tuples!(A, B);
plugin_tuples!(A, B, C);
plugin_tuples!(A, B, C, D);
plugin_tuples!(A, B, C, D, E);
plugin_tuples!(A, B, C, D, E, F);
plugin_tuples!(A, B, C, D, E, F, G);
plugin_tuples!(A, B, C, D, E, F, G, H);

/// The integrated runtime: one ECS world, its schedules and the loop that
/// runs them.
///
/// ```
/// use quasar_runtime::prelude::*;
///
/// #[derive(Resource, Default)]
/// struct Ticks(u32);
///
/// let mut app = App::new();
/// app.init_resource::<Ticks>()
///     .add_systems(FixedTick, |mut t: ResMut<Ticks>| t.0 += 1);
/// // Host-driven: 100 ms of frame time at the default 20 Hz is two ticks.
/// app.frame(std::time::Duration::from_millis(100));
/// assert_eq!(app.world().resource::<Ticks>().0, 2);
/// ```
pub struct App {
    world: World,
    /// By type and name.
    plugin_names: HashSet<(TypeId, String)>,
    plugins: Vec<Box<dyn Plugin>>,
    modes: HashMap<InternedScheduleLabel, ScheduleMode>,
    ordered_next: HashMap<InternedScheduleLabel, u32>,
    /// Schedules only run when all of theirs are true.
    conditions: HashMap<InternedScheduleLabel, Vec<Condition>>,
    started: bool,
    shut_down: bool,
    last_instant: Option<Instant>,
    tick_input: TickInput,
}

type Condition = Box<dyn ReadOnlySystem<In = (), Out = bool>>;

/// Presses and other one-frame input waiting for the next tick: at a tick
/// rate below the frame rate most frames run no tick, and a press in one of
/// them must still reach tick systems, once.
#[derive(Default)]
struct TickInput {
    waiting: FrameInput,
    /// How long `waiting` has waited.
    age: Duration,
    /// Ticks run this frame.
    ticks: u32,
    /// The frame's own input, while a tick sees a different one.
    frame: Option<FrameInput>,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    /// An app with the standard schedules, a 20 Hz [`Clock`], a real-time
    /// [`TimeSource`], [`FrameTime`], [`AppExit`], an empty
    /// [`Input`](crate::Input) and [`Role::Standalone`].
    pub fn new() -> Self {
        let mut world = World::new();
        world.init_resource::<Clock>();
        world.init_resource::<FrameTime>();
        world.init_resource::<AppExit>();
        world.init_resource::<Role>();
        world.init_resource::<InputResource>();
        world.init_resource::<crate::Gamepads>();
        world.insert_resource(TimeSource::Real);
        world.init_resource::<MessageRegistry>();
        world.init_resource::<Schedules>();
        let mut app = Self {
            world,
            plugin_names: HashSet::new(),
            plugins: Vec::new(),
            modes: HashMap::new(),
            ordered_next: HashMap::new(),
            conditions: HashMap::new(),
            started: false,
            shut_down: false,
            last_instant: None,
            tick_input: TickInput::default(),
        };
        for label in [
            Startup.intern(),
            Input.intern(),
            PreTick.intern(),
            FixedTick.intern(),
            PostTick.intern(),
            TickEnd.intern(),
            FrozenTick.intern(),
            AfterTick.intern(),
            BetweenTicks.intern(),
            PreFrame.intern(),
            Frame.intern(),
            Extract.intern(),
            Render.intern(),
            Shutdown.intern(),
            Suspend.intern(),
        ] {
            app.init_schedule(label);
        }
        app.set_schedule_mode(Startup, ScheduleMode::Ordered);
        app.set_schedule_mode(Shutdown, ScheduleMode::Ordered);
        app.set_schedule_mode(Suspend, ScheduleMode::Ordered);
        app.set_schedule_mode(Render, ScheduleMode::SingleThreaded);
        app.set_schedule_mode(TickEnd, ScheduleMode::Ordered);
        app.set_schedule_mode(PreFrame, ScheduleMode::Ordered);
        app.add_systems(Input, message_update_system.run_if(messages_due))
            .add_message::<StateChanged>();
        app
    }

    /// The ECS world.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// The ECS world, mutably.
    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// Creates an empty schedule under `label` if none exists. Custom
    /// schedules are run by the game (for example from an exclusive system
    /// with `world.run_schedule(label)`).
    pub fn init_schedule(&mut self, label: impl ScheduleLabel) -> &mut Self {
        let label = label.intern();
        let mut schedules = self.world.resource_mut::<Schedules>();
        if !schedules.contains(label) {
            schedules.insert(Schedule::new(label));
        }
        self.modes.entry(label).or_insert(ScheduleMode::Parallel);
        self.apply_mode(label);
        self
    }

    /// Sets how `label` runs its systems. Switching to
    /// [`ScheduleMode::Ordered`] chains systems added from then on.
    pub fn set_schedule_mode(
        &mut self,
        label: impl ScheduleLabel,
        mode: ScheduleMode,
    ) -> &mut Self {
        let label = label.intern();
        self.init_schedule(label);
        self.modes.insert(label, mode);
        self.apply_mode(label);
        self
    }

    /// How `label` runs its systems.
    pub fn schedule_mode(&self, label: impl ScheduleLabel) -> Option<ScheduleMode> {
        self.modes.get(&label.intern()).copied()
    }

    fn apply_mode(&mut self, label: InternedScheduleLabel) {
        let mode = self.modes[&label];
        let mut schedules = self.world.resource_mut::<Schedules>();
        let schedule = schedules.get_mut(label).expect("schedule initialized");
        match mode {
            #[cfg(feature = "multi_threaded")]
            ScheduleMode::Parallel => {
                schedule.set_executor(quasar_ecs::schedule::MultiThreadedExecutor::new());
            }
            _ => {
                schedule.set_executor(SingleThreadedExecutor::new());
            }
        }
    }

    /// Adds systems to a schedule. In an [`ScheduleMode::Ordered`] schedule
    /// the systems of one call run in the given order (they are chained) and
    /// after every system added by earlier calls.
    pub fn add_systems<M>(
        &mut self,
        label: impl ScheduleLabel,
        systems: impl IntoScheduleConfigs<ScheduleSystem, M>,
    ) -> &mut Self {
        let is_transition = quasar_ecs::states::is_transition(&label);
        let label = label.intern();
        if is_transition {
            self.modes.entry(label).or_insert(ScheduleMode::Ordered);
        }
        self.init_schedule(label);
        let ordered = self.modes[&label] == ScheduleMode::Ordered;
        let mut schedules = self.world.resource_mut::<Schedules>();
        let schedule = schedules.get_mut(label).expect("schedule initialized");
        if ordered {
            let n = self.ordered_next.entry(label).or_insert(0);
            let set = OrderedStep(label, *n);
            if *n > 0 {
                schedule.configure_sets(set.clone().after(OrderedStep(label, *n - 1)));
            }
            *n += 1;
            let configs: ScheduleConfigs<ScheduleSystem> = systems.chain().in_set(set);
            schedule.add_systems(configs);
        } else {
            schedule.add_systems(systems);
        }
        self
    }

    /// Runs `observer` right when an event happens, wherever that is:
    /// `app.add_observer(|gone: On<Remove, Enemy>| …)`.
    pub fn add_observer<M>(
        &mut self,
        observer: impl quasar_ecs::observer::IntoObserver<M>,
    ) -> &mut Self {
        self.world.add_observer(observer);
        self
    }

    /// Says when the systems of a set run: `app.configure_sets(FixedTick,
    /// BehaviourSystems.run_if(in_state(Playing)))`.
    pub fn configure_sets<M>(
        &mut self,
        label: impl ScheduleLabel,
        sets: impl IntoScheduleConfigs<quasar_ecs::schedule::InternedSystemSet, M>,
    ) -> &mut Self {
        let label = label.intern();
        self.init_schedule(label);
        let mut schedules = self.world.resource_mut::<Schedules>();
        let schedule = schedules.get_mut(label).expect("schedule initialized");
        schedule.configure_sets(sets);
        self
    }

    /// Runs a schedule only while `condition` is true, whoever added its
    /// systems: `app.add_schedule_condition(PostTick, in_state(Playing))`. It
    /// is looked at once, each time before the schedule would run. With
    /// several, all have to be true.
    ///
    /// Everything in the schedule stops, also what [`Plugin`]s do there: in
    /// [`PostTick`] and [`TickEnd`] that is physics and the places of things
    /// in the world. When it runs again, its systems see what changed since,
    /// but not messages and `RemovedComponents` that are gone by then.
    ///
    /// For the schedules that the app runs itself, from [`Startup`] to
    /// [`Shutdown`], not for `OnEnter` and `OnExit` or those that a game runs
    /// with `world.run_schedule`.
    pub fn add_schedule_condition<M>(
        &mut self,
        label: impl ScheduleLabel,
        condition: impl SystemCondition<M>,
    ) -> &mut Self {
        let mut condition: Condition = Box::new(IntoSystem::into_system(condition));
        condition.initialize(&mut self.world);
        let all = self.conditions.entry(label.intern()).or_default();
        all.push(condition);
        self
    }

    /// Runs a schedule, if its conditions are true.
    pub(crate) fn run_schedule(&mut self, label: impl ScheduleLabel) {
        if !self.conditions.is_empty()
            && let Some(conditions) = self.conditions.get_mut(&label.intern())
        {
            let mut is_due = true;
            for condition in conditions {
                // Each is asked, so that each sees every change.
                is_due &= match condition.run((), &mut self.world) {
                    Ok(is_true) => is_true,
                    // It asks for something that isn't there, as in `run_if`.
                    Err(RunSystemError::Skipped(_)) => false,
                    Err(error) => panic!("the condition of {label:?}: {error}"),
                };
            }
            if !is_due {
                return;
            }
        }
        self.world.run_schedule(label);
    }

    /// Adds a plugin, or a tuple of plugins. One of the same type and
    /// [`Plugin::name`] as an earlier one is skipped, so several plugins can
    /// add what they all need. Function pointers and closures that captured
    /// something are always added.
    pub fn add_plugins<M>(&mut self, plugins: impl Plugins<M>) -> &mut Self {
        plugins.add_to(self);
        self
    }

    fn add_plugin<P: Plugin>(&mut self, plugin: P) {
        let key = (TypeId::of::<P>(), plugin.name().to_owned());
        if !self.plugin_names.insert(key) && plugin.is_unique() {
            return;
        }
        plugin.build(self);
        self.plugins.push(Box::new(plugin));
    }

    /// Whether a plugin with this name was added.
    pub fn has_plugin(&self, name: &str) -> bool {
        self.plugin_names.iter().any(|(_, known)| known == name)
    }

    /// Inserts a resource.
    pub fn insert_resource<R: Resource>(&mut self, resource: R) -> &mut Self {
        self.world.insert_resource(resource);
        self
    }

    /// Inserts a resource's default (or `FromWorld`) value if missing.
    pub fn init_resource<R: Resource + FromWorld>(&mut self) -> &mut Self {
        self.world.init_resource::<R>();
        self
    }

    /// Registers a message type, so `MessageWriter<T>`/`MessageReader<T>`
    /// work. Systems of any schedule can read a message sent in any other:
    /// it is dropped once a whole frame with a tick has passed.
    pub fn add_message<T: Message>(&mut self) -> &mut Self {
        if !self.world.contains_resource::<Messages<T>>() {
            MessageRegistry::register_message::<T>(&mut self.world);
        }
        self
    }

    /// Adds a kind of state ([`quasar_ecs::states`]) that starts as `first`:
    /// the game's menu, loading, playing and paused. Its `OnEnter` runs
    /// after `Startup`.
    ///
    /// ```
    /// use quasar_runtime::prelude::*;
    ///
    /// #[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
    /// enum Screen { Menu, Playing, Paused }
    ///
    /// fn play(mut next: ResMut<NextState<Screen>>) { next.set(Screen::Playing) }
    /// fn start() {}
    /// fn walk() {}
    /// fn steer() {}
    ///
    /// let mut app = App::new();
    /// app.init_state(Screen::Menu)
    ///     .pause_in(Screen::Paused)
    ///     .add_systems(OnEnter(Screen::Playing), start)
    ///     .add_systems(FixedTick, walk.run_if(in_state(Screen::Playing)))
    ///     .add_systems(Frame, steer.run_if(on_top(Screen::Playing)))
    ///     .add_systems(Frame, play.run_if(on_top(Screen::Menu)));
    /// app.update();
    /// assert_eq!(*app.world().resource::<State<Screen>>().get(), Screen::Playing);
    /// ```
    pub fn init_state<S: States>(&mut self, first: S) -> &mut Self {
        quasar_ecs::states::add(&mut self.world, first);
        self
    }

    /// Stops the [`Clock`] while the game is in `state`, if nobody else is
    /// playing: in a shared game ([`Role`]) time goes on behind the menu.
    /// See [`App::pause_in_if`] to decide otherwise.
    pub fn pause_in<S: States>(&mut self, state: S) -> &mut Self {
        self.pause_in_if(state, |world| {
            matches!(world.resource::<Role>(), Role::Standalone)
        })
    }

    /// Stops the [`Clock`] while the game is in `state`, if `may` says so
    /// when the state starts.
    pub fn pause_in_if<S: States>(
        &mut self,
        state: S,
        may: impl Fn(&World) -> bool + Send + Sync + 'static,
    ) -> &mut Self {
        self.world.init_resource::<Pauses>();
        let key = (TypeId::of::<S>(), format!("{state:?}"));
        let same = key.clone();
        self.add_systems(OnEnter(state.clone()), move |world: &mut World| {
            // A clock that someone else stopped is theirs to start.
            let ours = !world.resource::<Pauses>().0.is_empty();
            if may(world) && (ours || !world.resource::<Clock>().is_frozen()) {
                world.resource_mut::<Pauses>().0.insert(key.clone());
                world.resource_mut::<Clock>().freeze();
            }
        })
        .add_systems(OnExit(state), move |world: &mut World| {
            let mut pauses = world.resource_mut::<Pauses>();
            if pauses.0.remove(&same) && pauses.0.is_empty() {
                world.resource_mut::<Clock>().unfreeze();
            }
        })
    }

    /// Sets the network role.
    pub fn set_role(&mut self, role: Role) -> &mut Self {
        self.world.insert_resource(role);
        self
    }

    /// Replaces the simulation clock (for example `Clock::new(60.0, 8)`).
    pub fn set_clock(&mut self, clock: Clock) -> &mut Self {
        self.world.insert_resource(clock);
        self
    }

    /// Sets where [`App::update`] takes frame time from.
    pub fn set_time_source(&mut self, source: TimeSource) -> &mut Self {
        self.world.insert_resource(source);
        self
    }

    /// Finishes plugins and runs `Startup`. Called automatically by the
    /// first frame; call it yourself to inspect the world before that.
    pub fn startup(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        // One that is finished may add others.
        while !self.plugins.is_empty() {
            for plugin in std::mem::take(&mut self.plugins) {
                plugin.finish(self);
            }
        }
        self.run_schedule(Startup);
        states::apply(&mut self.world);
    }

    /// Runs one frame with time taken from the [`TimeSource`].
    pub fn update(&mut self) {
        let elapsed = match *self.world.resource::<TimeSource>() {
            TimeSource::Fixed(dt) => dt,
            TimeSource::Real => {
                let now = Instant::now();
                let dt = self
                    .last_instant
                    .map_or(Duration::ZERO, |last| now.duration_since(last));
                self.last_instant = Some(now);
                dt
            }
        };
        self.frame(elapsed);
    }

    /// Runs one frame for `elapsed` frame time: `Input`, then
    /// `PreTick`/`FixedTick`/`PostTick` for every due tick, then `Frame`,
    /// `Extract` and `Render`. Host-driven games call this from their own
    /// loop.
    pub fn frame(&mut self, elapsed: Duration) {
        self.begin_frame(elapsed);
        self.end_frame();
    }

    /// The first half of a frame: `Input` and the due ticks. Followed by
    /// [`App::end_frame`]. Split so a windowed runner can run `Render` only
    /// when a redraw is due.
    pub fn begin_frame(&mut self, elapsed: Duration) {
        self.startup();
        {
            let mut time = self.world.resource_mut::<FrameTime>();
            time.frame += 1;
            time.delta = elapsed;
            time.elapsed += elapsed;
        }
        self.run_schedule(Input);
        states::apply(&mut self.world);
        let due = if self.world.contains_resource::<FramePlanner>() {
            self.world
                .resource_scope(|world, mut planner: Mut<FramePlanner>| {
                    world
                        .resource_mut::<Clock>()
                        .plan_with(elapsed, planner.0.as_mut())
                })
        } else {
            self.world.resource_mut::<Clock>().plan(elapsed)
        };
        self.tick_input.ticks = 0;
        for _ in 0..due {
            self.frame_tick();
        }
        let frozen = self.world.resource::<Clock>().frozen_ticks_this_frame();
        for _ in 0..frozen {
            self.frozen_tick();
        }
        let start = Instant::now();
        loop {
            let budget = self.world.resource::<Clock>().sprint_budget();
            if start.elapsed() >= budget || !self.world.resource_mut::<Clock>().take_sprint_tick() {
                break;
            }
            self.frame_tick();
            if self.exit_requested().is_some() {
                break;
            }
        }
        // `Frame` systems see the frame's own input again, without what
        // tick systems consumed.
        if let Some(mut frame) = self.tick_input.frame.take() {
            let mut input = self.world.resource_mut::<InputResource>();
            frame.consume_as(&input.0);
            input.0 = frame;
        }
    }

    /// A tick within a frame: the first one gets the one-frame input of the
    /// frames since the last tick, later ones only what is held.
    fn frame_tick(&mut self) {
        let state = &mut self.tick_input;
        // Systems may have removed the resource.
        if let Some(mut input) = self.world.get_resource_mut::<InputResource>() {
            if state.ticks == 0 && state.waiting.has_transient() {
                state.frame = Some(input.0.clone());
                input.0.prepend_transient(&state.waiting);
            } else if state.ticks > 0 && input.0.has_transient() {
                match &mut state.frame {
                    Some(frame) => frame.consume_as(&input.0),
                    None => state.frame = Some(input.0.clone()),
                }
                input.0.clear_transient();
            }
        }
        state.waiting.clear_transient();
        state.age = Duration::ZERO;
        state.ticks += 1;
        self.fixed_tick();
    }

    /// Keeps this frame's presses for the next tick when none ran. They are
    /// dropped when ticks stop (a frozen clock), so a press made while the
    /// game is paused does nothing when it goes on.
    fn keep_input_for_tick(&mut self) {
        if self.tick_input.ticks > 0 {
            return;
        }
        let clock = self.world.resource::<Clock>();
        let limit = clock.tick_interval() * 2;
        let state = &mut self.tick_input;
        state.age += self.world.resource::<FrameTime>().delta;
        if clock.is_frozen() || state.age > limit {
            state.waiting.clear_transient();
            state.age = Duration::ZERO;
            return;
        }
        if let Some(input) = self.world.get_resource::<InputResource>()
            && input.0.has_transient()
        {
            let mut waiting = input.0.clone();
            waiting.prepend_transient(&state.waiting);
            state.waiting = waiting;
        }
    }

    /// The second half of a frame: `Frame`, `Extract` and `Render`.
    pub fn end_frame(&mut self) {
        self.end_frame_without_render();
        self.render();
    }

    /// The second half of a frame without `Render` (the windowed runner calls
    /// [`App::render`] separately).
    pub fn end_frame_without_render(&mut self) {
        self.run_schedule(PreFrame);
        self.run_schedule(Frame);
        states::apply(&mut self.world);
        self.keep_input_for_tick();
        self.run_schedule(Extract);
        // Not in `render`, which a hidden window skips.
        self.world.clear_trackers();
    }

    /// Runs the `Render` schedule.
    pub fn render(&mut self) {
        self.run_schedule(Render);
    }

    /// Runs exactly one fixed tick (`PreTick`, `FixedTick`, `PostTick`)
    /// regardless of the clock's timing. Messages and removals are kept until
    /// a frame passes; without frames, use [`App::step_tick`].
    pub fn fixed_tick(&mut self) {
        self.startup();
        self.world.resource_mut::<Clock>().begin_tick();
        self.run_schedule(PreTick);
        self.run_schedule(FixedTick);
        self.run_schedule(PostTick);
        self.run_schedule(TickEnd);
        states::apply(&mut self.world);
        self.run_schedule(AfterTick);
    }

    /// Runs one fixed tick for a game that has no frames (lock-step sessions,
    /// comparisons): it also moves messages on and forgets old removals, as a
    /// frame would. What a tick sends or removes can be read until the end of
    /// the next one.
    pub fn step_tick(&mut self) {
        self.startup();
        self.world
            .run_system_cached(message_update_system)
            .expect("messages move on");
        self.world.clear_trackers();
        self.fixed_tick();
    }

    /// Runs the `FrozenTick` schedule once (the work that continues while the
    /// clock is frozen). The tick counter does not advance.
    pub fn frozen_tick(&mut self) {
        self.startup();
        self.run_schedule(FrozenTick);
        states::apply(&mut self.world);
        self.run_schedule(AfterTick);
    }

    /// Runs `n` fixed ticks.
    pub fn run_ticks(&mut self, n: u64) {
        for _ in 0..n {
            self.fixed_tick();
        }
    }

    /// The error that ended the app (see [`AppExit::fail`]).
    pub fn exit_error(&self) -> Option<&str> {
        self.world
            .get_resource::<AppExit>()
            .and_then(AppExit::error)
    }

    /// The exit code requested by a system, if any.
    pub fn exit_requested(&self) -> Option<i32> {
        self.world.resource::<AppExit>().code()
    }

    /// Runs `Shutdown` once.
    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.run_schedule(Shutdown);
    }
}
