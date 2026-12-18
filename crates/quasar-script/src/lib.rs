//! Hosted script VMs for the engine layer.
//!
//! Large games run content scripts in their own interpreters: Black Ops runs
//! GSC, MattMC runs `.mcfunction` data packs. Quasar does not ship a script
//! language; it gives such interpreters a home in the tick:
//!
//! * [`ScriptVm`]: the trait an interpreter implements. The host calls
//!   [`ScriptVm::step`] once per tick with a [`Budget`] and a
//!   [`ScriptContext`].
//! * [`Scheduler`]: deterministic script threads with GSC semantics:
//!   `wait` (sleep until a level time), `waittill` (sleep until an object is
//!   notified of an event), `notify`, `endon`-style kills. Threads always run
//!   in creation order, so a run replays exactly.
//! * [`ScriptContext`]: what a VM may touch: the ECS world, native
//!   functions ([`Natives`]), registered components by field path (through
//!   `quasar-reflect`), the console and an optional [`Debugger`].
//! * [`ScriptHost`]: owns a VM with its budget, label and statistics. With
//!   the `runtime` feature, [`ScriptPlugin`] runs it as an exclusive system
//!   in any schedule (usually `FixedTick`, before or after the game's own
//!   systems).

mod host;
mod scheduler;
mod value;

pub use host::{
    Budget, Console, DebugAction, Debugger, EntityResolver, NativeFn, Natives, ScriptContext,
    ScriptError, ScriptHost, ScriptStats, ScriptVm, StepReport,
};
#[cfg(feature = "runtime")]
pub use host::{ScriptPlugin, run_script_host};
pub use scheduler::{Scheduler, ThreadId, ThreadState, Wake};
pub use value::{ObjectKey, Value};
