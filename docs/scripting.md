# Hosted script VMs

Large games run content scripts in their own interpreters: Black Ops runs
GSC, MattMC runs `.mcfunction` data packs. Quasar does not ship a script
language. `quasar-script` gives such an interpreter a place in the tick and
the services it needs.

## The VM trait

A game's interpreter implements `ScriptVm`:

```rust
pub trait ScriptVm: Send + Sync + 'static {
    fn label(&self) -> &str; // profiler and console label
    fn step(&mut self, ctx: &mut ScriptContext<'_>) -> Result<StepReport, ScriptError>;
}
```

`ScriptHost<V>` owns the VM with its `Natives`, `Budget`, `Console`,
optional `Debugger` and `ScriptStats` (steps, instructions, wall time,
budget overruns, errors). Call `host.step(world, level_time_ms)` once per
tick, or add `ScriptPlugin::<V>` (feature `runtime`) to run it in
`FixedTick`; `run_script_host::<V>` is the same system for other
schedules.

## Threads, waits and notifies

`Scheduler` keeps script threads with GSC semantics. A VM keeps each
thread's own state (program counter, locals) keyed by `ThreadId` and asks
the scheduler which threads may run:

- `wait(id, ms)` sleeps until a level time; a thread never wakes in the
  step it fell asleep in, so `wait 0` yields to the next step.
- `waittill(id, object, event)` sleeps until `notify(object, event, args)`;
  the woken thread gets the arguments with `take_args`.
- `endon(id, object, event)` kills the thread when that event is notified.
- `runnable()` returns ready threads in creation order, so a run replays
  exactly. Threads woken during a step run later in the same step.

## Context

`ScriptContext` is what a VM may touch during a step:

- `charge(n)` counts instructions against the `Budget`; when it returns
  false the VM yields and the thread continues next step, in order.
  Instruction budgets are deterministic; a wall-time budget is optional.
- `call(name, args)` calls a game native (`Natives::add`).
- `field(entity, "Type.field")` and `set_field` read and write components
  registered with `quasar-reflect`, for entities named by game IDs
  (`Natives::set_resolver` maps an ID to its entity).
- `print` writes to the console; `statement(thread, location)` reports to
  the debugger, which can pause the step at that statement.

## Shooter fixture

`examples/nightwatch/src/script.rs` is a tiny GSC-like language hosted this
way (threads, `wait`, `waittill`, `notify`, `endon`, natives that spawn and
move pool entities, reflected field access). `scripts/wave.nws` runs a
scripted wave in the 1,024-slot pool, and `cargo test -p nightwatch
--no-default-features --test script` checks its output, timing, entity
state and exact replay.
