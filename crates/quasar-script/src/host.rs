//! The VM trait, its context, and the host that runs it each tick.
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use quasar_ecs::prelude::*;

use crate::{ThreadId, Value};

/// A script failure: a bad script, a missing native, a bad field path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError(pub String);

impl ScriptError {
    /// An error with a message.
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScriptError {}

/// How much a VM may do in one step. A VM charges every instruction with
/// [`ScriptContext::charge`] and yields when it returns false; threads left
/// ready continue next step, in the same order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    /// Instructions per step.
    pub instructions: u64,
    /// Wall time per step. `None` keeps steps deterministic (instruction
    /// budgets only); set it for tools and soak tests.
    pub time: Option<Duration>,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            instructions: 100_000,
            time: None,
        }
    }
}

/// What one step did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepReport {
    /// Instructions charged.
    pub instructions: u64,
    /// Thread resumptions.
    pub threads_run: u32,
    /// The budget ran out with threads still ready.
    pub out_of_budget: bool,
    /// A debugger paused execution.
    pub paused: bool,
}

/// A function scripts call into the game (`spawn`, `setorigin`, ...).
pub type NativeFn = Arc<dyn Fn(&mut World, &[Value]) -> Result<Value, ScriptError> + Send + Sync>;

/// Maps a script's game ID (`Value::Entity`) to an ECS entity.
pub type EntityResolver = fn(&World, u32) -> Option<Entity>;

/// The native functions a game exposes to scripts, and how script entity
/// IDs map to ECS entities.
#[derive(Clone, Default)]
pub struct Natives {
    functions: BTreeMap<String, NativeFn>,
    resolver: Option<EntityResolver>,
}

impl Natives {
    /// No natives.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds (or replaces) a native.
    pub fn add(
        &mut self,
        name: &str,
        f: impl Fn(&mut World, &[Value]) -> Result<Value, ScriptError> + Send + Sync + 'static,
    ) -> &mut Self {
        self.functions.insert(name.to_string(), Arc::new(f));
        self
    }

    /// Sets how `Value::Entity` IDs find their entities (for reflected
    /// field access).
    pub fn set_resolver(&mut self, resolver: EntityResolver) -> &mut Self {
        self.resolver = Some(resolver);
        self
    }

    /// Whether a native exists.
    pub fn contains(&self, name: &str) -> bool {
        self.functions.contains_key(name)
    }

    /// Native names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.functions.keys().map(String::as_str)
    }
}

/// Script output, labelled by VM.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Console {
    lines: Vec<String>,
}

impl Console {
    /// Appends a line.
    pub fn print(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    /// Lines so far.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Takes the lines so far.
    pub fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }
}

/// What a debugger wants after seeing a statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugAction {
    /// Keep running.
    Continue,
    /// Stop this step here; the same statement runs first next step.
    Pause,
}

/// Debugger hook: VMs report each statement they are about to run.
pub trait Debugger: Send + Sync {
    /// `location` is VM-defined (for example `file:line`).
    fn statement(&mut self, thread: ThreadId, location: &str) -> DebugAction;
}

/// What a VM may touch during a step.
pub struct ScriptContext<'a> {
    /// The ECS world.
    pub world: &'a mut World,
    /// Level time (ms).
    pub now: u64,
    natives: &'a Natives,
    console: &'a mut Console,
    debugger: Option<&'a mut (dyn Debugger + 'static)>,
    budget: Budget,
    started: Instant,
    used: u64,
}

impl ScriptContext<'_> {
    /// Charges `n` instructions. Returns false when the budget is spent:
    /// the VM should yield, leaving the thread ready.
    pub fn charge(&mut self, n: u64) -> bool {
        self.used += n;
        self.used <= self.budget.instructions
            && self.budget.time.is_none_or(|t| self.started.elapsed() < t)
    }

    /// Instructions charged so far this step.
    pub fn used(&self) -> u64 {
        self.used
    }

    /// Calls a native.
    pub fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, ScriptError> {
        let f = self
            .natives
            .functions
            .get(name)
            .ok_or_else(|| ScriptError(format!("unknown function '{name}'")))?
            .clone();
        f(self.world, args)
    }

    fn entity(&self, id: &Value) -> Result<Entity, ScriptError> {
        let Value::Entity(id) = id else {
            return Err(ScriptError(format!("{id} is not an entity")));
        };
        let resolve = self
            .natives
            .resolver
            .ok_or_else(|| ScriptError("no entity resolver registered".into()))?;
        resolve(self.world, *id).ok_or_else(|| ScriptError(format!("entity {id} does not exist")))
    }

    /// Reads a registered component field (`Type.field`) of a script
    /// entity through `quasar-reflect`.
    pub fn field(&self, entity: &Value, path: &str) -> Result<Value, ScriptError> {
        let e = self.entity(entity)?;
        let json = quasar_reflect::reflect_get(self.world, e, path)
            .map_err(|err| ScriptError(err.to_string()))?;
        Value::from_json(&json).ok_or_else(|| ScriptError(format!("{path} is not a script value")))
    }

    /// Writes a registered component field of a script entity.
    pub fn set_field(
        &mut self,
        entity: &Value,
        path: &str,
        value: &Value,
    ) -> Result<(), ScriptError> {
        let e = self.entity(entity)?;
        quasar_reflect::reflect_set(self.world, e, path, value.to_json())
            .map_err(|err| ScriptError(err.to_string()))
    }

    /// Prints to the console.
    pub fn print(&mut self, line: impl Into<String>) {
        self.console.print(line);
    }

    /// Reports a statement to the debugger, if one is attached.
    pub fn statement(&mut self, thread: ThreadId, location: &str) -> DebugAction {
        match &mut self.debugger {
            Some(d) => d.statement(thread, location),
            None => DebugAction::Continue,
        }
    }
}

/// A content-script interpreter hosted in the tick.
pub trait ScriptVm: Send + Sync + 'static {
    /// The profiler and console label (for example `gsc` or `mcfunction`).
    fn label(&self) -> &str;

    /// Runs ready threads until none are left or the budget is spent.
    fn step(&mut self, ctx: &mut ScriptContext<'_>) -> Result<StepReport, ScriptError>;
}

/// Timing and counters for a hosted VM.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptStats {
    /// The VM's label.
    pub label: String,
    /// Steps run.
    pub steps: u64,
    /// Instructions charged in total.
    pub instructions: u64,
    /// Steps that ran out of budget.
    pub out_of_budget: u64,
    /// Steps that failed.
    pub errors: u64,
    /// Wall time in total.
    pub total: Duration,
    /// Slowest step.
    pub max: Duration,
}

/// A VM with its natives, budget, console, debugger and statistics (a
/// resource when used with [`ScriptPlugin`]).
#[derive(Resource)]
pub struct ScriptHost<V: ScriptVm> {
    /// The interpreter.
    pub vm: V,
    /// Native functions.
    pub natives: Natives,
    /// Per-step budget.
    pub budget: Budget,
    /// Script output.
    pub console: Console,
    debugger: Option<Box<dyn Debugger>>,
    stats: ScriptStats,
    last_error: Option<ScriptError>,
}

impl<V: ScriptVm> ScriptHost<V> {
    /// Hosts `vm` with `natives` and the default budget.
    pub fn new(vm: V, natives: Natives) -> Self {
        let label = vm.label().to_string();
        Self {
            vm,
            natives,
            budget: Budget::default(),
            console: Console::default(),
            debugger: None,
            stats: ScriptStats {
                label,
                ..ScriptStats::default()
            },
            last_error: None,
        }
    }

    /// Attaches (or detaches) a debugger.
    pub fn set_debugger(&mut self, debugger: Option<Box<dyn Debugger>>) {
        self.debugger = debugger;
    }

    /// Statistics.
    pub fn stats(&self) -> &ScriptStats {
        &self.stats
    }

    /// The last step's error, if it failed.
    pub fn last_error(&self) -> Option<&ScriptError> {
        self.last_error.as_ref()
    }

    /// Runs one step at level time `now` (ms).
    pub fn step(&mut self, world: &mut World, now: u64) -> Result<StepReport, ScriptError> {
        let started = Instant::now();
        let mut ctx = ScriptContext {
            world,
            now,
            natives: &self.natives,
            console: &mut self.console,
            debugger: self.debugger.as_deref_mut(),
            budget: self.budget,
            started,
            used: 0,
        };
        let result = self.vm.step(&mut ctx);
        let elapsed = started.elapsed();
        let s = &mut self.stats;
        s.steps += 1;
        s.total += elapsed;
        s.max = s.max.max(elapsed);
        match &result {
            Ok(r) => {
                s.instructions += r.instructions;
                s.out_of_budget += u64::from(r.out_of_budget);
                self.last_error = None;
            }
            Err(e) => {
                s.errors += 1;
                self.console
                    .print(format!("[{}] error: {e}", self.stats.label));
                self.last_error = Some(e.clone());
            }
        }
        result
    }
}

/// Runs a hosted VM each `FixedTick` (with the `runtime` feature).
///
/// Level time is the runtime clock's tick count times its step. Insert the
/// [`ScriptHost`] resource before the first tick. To run it in another
/// schedule or order, add [`run_script_host`] yourself instead.
#[cfg(feature = "runtime")]
pub struct ScriptPlugin<V: ScriptVm>(std::marker::PhantomData<fn() -> V>);

#[cfg(feature = "runtime")]
impl<V: ScriptVm> Default for ScriptPlugin<V> {
    fn default() -> Self {
        Self(std::marker::PhantomData)
    }
}

#[cfg(feature = "runtime")]
impl<V: ScriptVm> quasar_runtime::Plugin for ScriptPlugin<V> {
    fn build(&self, app: &mut quasar_runtime::App) {
        app.add_systems(quasar_runtime::FixedTick, run_script_host::<V>);
    }
}

/// The system [`ScriptPlugin`] adds: steps the host at the clock's level
/// time. Errors are kept in [`ScriptHost::last_error`] and the console.
#[cfg(feature = "runtime")]
pub fn run_script_host<V: ScriptVm>(world: &mut World) {
    let now = {
        let clock = world.resource::<quasar_runtime::Clock>();
        clock.tick() * clock.step_duration().as_millis() as u64
    };
    world.resource_scope(|world, mut host: Mut<ScriptHost<V>>| {
        let _ = host.step(world, now);
    });
}
