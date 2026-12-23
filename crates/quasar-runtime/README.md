# quasar-runtime

Quasar's integrated runtime.

An `App` owns one ECS world (from `quasar-ecs`), the schedules that run
on it and the loop that drives them. Games build an app from
`Plugin`s and run it with `run_headless` or `run_windowed`, or drive
it from their own loop with `App::frame` and `App::fixed_tick`
(host-driven mode, used while an existing game migrates).

## Frame order

`Startup` runs once. Each frame then runs:

1. `Input`
2. For every due tick: `PreTick`, `FixedTick`, `PostTick`, then the
   engine's `TickEnd` (state hashing in deterministic mode); while the
   clock is frozen, `FrozenTick` once per step instead
3. `Frame`, `Extract`, `Render`

The `Clock` decides how many ticks are due: fixed rate (20 Hz by
default) with a catch-up cap, plus freeze, single-step and sprint. A game
can plan the ticks itself with a `FramePlanner` resource (a
`TickPlanner`), for example to tick on exactly the frames a reference
implementation's timer does.

A change of [state](../../docs/whole-games.md#states) that was asked for
happens before the next tick, or at the end of the frame. `App::init_state`
adds a kind of state, and `App::pause_in` stops the clock while one is on.

## Input and files

Every app has an `Input` resource, in a window or not. `VirtualInput` plays
the game from code (`InputCommand` lines such as `press KeyD`): remote
control, the editor and tests use it. A key pressed between two ticks reaches
exactly one tick.

With the `gamepads` feature, controllers play the window's `Input` too, and the
`Gamepads` resource makes the one in use vibrate. See
[controller input](../../docs/controller-input.md#in-a-game-made-of-components).

`game_dir("scenes/main.scene.json", project)` finds the game's files: beside
the program in a finished build, else in the source project.
`main_scene(include_str!("../../quasar.toml"))` is the scene a game starts
with, as its project file says.

## Server loops

`run_server` is the loop for servers: instead of frames it runs a
configurable order of stages per iteration (`Input`, due ticks,
`BetweenTicks` background work until a deadline), paced by a
`PacingPolicy`. It supports idle pause and sprints without waits.
`ListenServer` runs the same loop on its own thread with its own world
and clock, for singleplayer (an integrated server) next to a client app.

## Executors

Every schedule has a `ScheduleMode`. `Parallel` (the default) runs
non-conflicting systems at the same time. `Ordered` runs systems one at a
time in exactly the order they were added, which parity simulations need.
Exclusive systems (`fn(&mut World)`) take the whole world in any mode.

`Startup`, `Shutdown` and `TickEnd` are ordered; `Render` is
single-threaded.

## Deterministic mode

The `determinism::Determinism` plugin makes the tick schedules ordered,
adds seeded RNG streams, and hashes registered state after every tick into a
`determinism::TickJournal` whose `first_divergence` names the first differing
tick and part. It keeps the last 72,000 ticks, an hour at 20 a second, unless
you give it another limit.

Every lower Quasar crate stays usable without this runtime.

## Using it

```toml
[dependencies]
quasar-runtime = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release.

Guide: [Engine layer](../../docs/engine-layer.md). All crates: [docs/crates.md](../../docs/crates.md).
