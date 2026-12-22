# Engine layer: decision record

Status: approved by Matt on 2026-12-17. Tracking issue: #119. Full design
and research: the "Quasar engine layer design" document linked from #119.

## Goal

MattMC and Black Ops become full Quasar games: their worlds, simulation,
rendering and networking run on Quasar's runtime, ECS, world, renderers and
net stack, with no game-owned engine code left. Today they cannot, only
because that infrastructure does not exist yet. Everything is designed to
reproduce both games exactly (they are parity ports scored against an
original), built and proven inside Quasar first on two reference fixtures,
and only then adopted by each game one subsystem at a time.

The integrated layer is optional. Every lower crate stays usable alone, and
games keep owning ordinary Cargo projects.

## Crates

| Crate | Job | Status |
|---|---|---|
| `quasar-ecs` | Facade over standalone `bevy_ecs` (pinned), plus insertion-ordered entity lists, game IDs and fixed-slot pools | Phase 1 |
| `quasar-ecs-macros` | Derives that target the facade, so games never name `bevy_ecs` | Phase 1 |
| `quasar-runtime` | App builder, plugins, schedules and executors, clock, run modes, roles | Phase 1 |
| `quasar-test` | Parity harness: scripted input, lock-step bots, capture gates, golden images, verify mode | Phase 1 |
| `quasar-tools` | Cvars, commands, console, remote-control API | Phase 1 |
| `quasar` | Umbrella crate with a feature per subsystem | Phase 1 |
| `quasar-reflect`, `quasar-scene`, `quasar-world` | Registration, scene documents, levels and streaming with voxel and brush backends | Phase 2 |
| `quasar-render-graph` | Frame composer, extract step, submit thread | Phase 3 |
| `quasar-replicate` | Transports, sessions, replication core, codecs, prediction | Phase 4 |
| `quasar-systems` | Joins physics, pathfinding, building, tile maps, sprite sheets, particles, sound and UI to a game's entities ([Game components](components.md)) | After phase 7 |
| `quasar-script` | Interface for hosted script VMs | Phase 5 |
| `quasar-editor` | Undoable scene commands shared by an editor shell on `quasar-ui`, a CLI and remote control | Phase 6 |
| `quasar-memory` | Generational pools, epoch arenas, scratch vectors, memory budgets, counting allocator (a lower crate, usable alone) | Phase 7 |

## Runtime contract

This adopts the runtime contract of #52: one authoritative runtime state
(no second object model kept in sync), stable authoring IDs mapped to
runtime handles, everything drivable headlessly, and escape hatches to every
lower crate. It goes further than #52 on one point: keeping a big game's
world outside the ECS is only a migration step, not the end state.

### Frame

`Startup` runs once (ordered). Each frame runs `Input`, then
`PreTick` / `FixedTick` / `PostTick` once per due tick, then `Frame`,
`Extract` and `Render`. `PreFrame` runs just before the ticks. A message waits
until a frame with a tick has seen it, so systems in ticks and in `Frame` both
read every one. `Shutdown` runs once (ordered). The clock defaults
to 20 Hz with a catch-up cap and supports freeze, single-step and sprint.

Time past the catch-up cap follows the clock's `Backlog` policy: `Drop`
(default; skip ahead, as a Minecraft server does), `Keep` (run it in later
frames) or `DropWhole` (drop the whole ticks past the cap but keep the
fraction into the next tick, so interpolation does not jump after a hitch,
as Minecraft's client timer does). `run_server`'s `FixedRate` pacing honours
the same policy.

A game can plan ticks itself: insert a `FramePlanner` resource holding a
`TickPlanner` (a trait, or any `FnMut(&Clock, Duration) -> TickPlan`
closure) and each frame asks it how many ticks to run and what
interpolation to render with, in place of the clock's accumulator. Use it
to tick on exactly the frames a reference implementation's timer does, or
to take ticks from the network, lock-step input or a replay. Freeze, `step`
and sprint still work around it; `Clock::ticks_this_frame()` and
`interpolation()` report the plan, and `Clock::plan_with` does the same for
code that drives the clock itself.

### Executors

* **Parallel** (default): non-conflicting systems run at the same time.
* **Ordered**: systems run one at a time in exactly the order they were
  added; commands apply between them in that order. Parity simulations use
  it.
* **SingleThreaded**: one thread, explicit constraints only.

Exclusive systems (`fn(&mut World)`) work in every mode.

### Run modes and roles

* Owned loop: `run_windowed` (through `quasar-app`'s desktop runner) or
  `run_headless`.
* Host-driven (transitional): a game's existing loop calls `App::frame` or
  `App::fixed_tick`.
* Server loop: `run_server` for dedicated servers. There are no frames:
  each iteration runs a configurable order of stages (`Input`, due ticks,
  `BetweenTicks` background work until a deadline) and sleeps until the next
  tick. A `PacingPolicy` (default `FixedRate`) decides when to tick, when a
  server that fell behind skips ahead, and the background-work deadline.
  While the clock is frozen `FrozenTick` runs instead of ticks; `ServerIdle`
  with `idle_pause_after` stops ticking when the game reports idle; sprints
  run ticks back to back without waits and end with a `SprintReport` (#124).
* Listen server on its own thread: `ListenServer::spawn` runs a server app
  with `run_server` on a thread with its own world and clock, so client
  frames and server ticks never wait for each other. Its `ServerHandle`
  pauses (no replay on resume) and stops it (finish the stage, run
  `Shutdown`, report saving progress); panics and `AppExit::fail` errors
  arrive in the client as `ServerEvent`s through `ListenServerPlugin` (#123).
  `ListenServer::builder()` names the server thread and sets its stack size
  (`thread_name`, `stack_size`, `handle`, then `spawn`).
* Roles: standalone, client, server, listen (server and client in one
  process and one app over an in-memory transport). An integrated server on
  its own thread uses `Role::Server`, so it runs the dedicated server's
  plugins.

### Determinism

Parity simulations are entity-major: one entity's whole update runs before
the next entity's, and reordering changes results. So a parity tick is one
ordered exclusive system that walks an insertion-ordered list
(`quasar_ecs::order::run_in_order`). No ECS keeps spawn order after
despawns (all four measured libraries reorder), so Quasar keeps its own
ordered lists, game IDs that are never recycled, and slot pools for
`gentities`-style entities. Deterministic mode adds ordered collections,
per-entity and per-system RNG streams, a math policy and per-tick hashing
through `quasar-sim`.

### Escape hatches (permanent)

* Any system can take the raw wgpu device, queue and current frame.
* Any schedule can be replaced or wrapped; any built-in plugin left out.
* Every lower crate stays usable without the runtime.

### Transitional bridges (removed after migration)

* Host-driven stepping.
* Legacy adapters that let engine tools see a game's old storage.

## Decisions

| # | Decision | Chosen |
|---|---|---|
| 1 | ECS backend | Standalone `bevy_ecs` behind the `quasar-ecs` facade, plus Quasar's ordered lists, game IDs and slot pools. A custom storage is reconsidered only if the ordered pass costs more than about 5% of a MattMC-shaped tick (see `docs/benchmarks/ecs.md`). |
| 2 | Where Java and original-game compatibility lives | Mechanisms (ordered collections, RNG streams, math policies) in core crates; Java- or game-specific algorithms (Java's `Random`, fastutil order, Minecraft's `Mth` tables) live in the game that needs them: Quasar does not promise Java compatibility. |
| 3 | Where Minecraft formats and protocol live | In MattMC, as codecs and policies on Quasar traits. Quasar tests the traits with its own fixture formats. |
| 4 | Parity bar during migration | Identical results in verify mode at every step. |
| 5 | Networking model | One replication core with pluggable wire-protocol codecs. |
| 6 | Scene format | A Rust builder API first, then a diff-friendly text format. |
| 7 | Scripting | Rust for all game code, plus a hosted-VM interface for content scripts (Black Ops' GSC files, Minecraft data-pack functions). No built-in scripting language. |
| 8 | Render integration level | wgpu level through `vulkanic-gal`; MattMC's `mattmc-gal` retires when its renderer migrates. |
| 9 | First adopter | Black Ops for the runtime, MattMC for tools and the test harness, both in Phase 1. |
| 10 | Reference fixtures | Grow `examples/voxel-blocks` (MattMC-shaped) and `examples/nightwatch` (Black Ops-shaped). See `docs/engine-fixtures.md`. |
| 11 | REQUIREMENTS.md | Updated with the full-Quasar-games goal and the determinism and parity requirements. |

## Phases

| Phase | Builds | Epic |
|---|---|---|
| 0 | Decision record, ECS benchmark, fixture specs | #109 |
| 1 | Runtime, ECS, determinism, harness, tools, umbrella | #110 |
| 2 | Scenes, reflection, world (voxel and brush), scoped jobs | #111 |
| 3 | Render graph, submit thread, renderer growth, programmable passes | #112 |
| 4 | Replication: transports, sessions, codecs, prediction | #113 |
| 5 | Script VMs, assets, registries | #114 |
| 6 | Shader-pack pipeline, LOD terrain, editor | #115 |
| 7 | Budgets, scaling, `quasar-memory` | #116 |

Fixture budgets: each `examples/<fixture>/budgets.json` lists release runs
of the fixture with the most each metric may reach (tick and server
milliseconds, settle time, peak heap from `quasar-memory`'s counting
allocator, peak RSS, wall time). `python3 tools/check_budgets.py` runs
them and fails on any metric over budget or missing; it also checks that
Voxel Blocks on 32 worker threads produces the same world hash as on the
default count. `tools/full_checks.py` runs every budget (and checks that a
shrunken budget fails); the Check workflow runs the memory budgets on pull
requests, except for runs that open a window (`"display": true`).

Migration epics: MattMC #117, Black Ops #118. A game moves a subsystem only
after the matching fixture gate passes, behind a switch with verify mode.
