# Apps and schedules

An `App` holds the ECS world, the schedules that your systems run in, and the
clock that decides how often the simulation ticks. Every Quasar game builds one
from plugins and then runs it, in a window or without one.

```rust
#[derive(Component)]
struct Spin(f32);

struct MyGame;

impl Plugin for MyGame {
    fn build(&self, app: &mut App) {
        app.set_clock(Clock::new(60.0, 8));
        app.add_plugins(ComponentsPlugin);
        app.add_systems(FixedTick, spin);
    }
}

fn spin(clock: Res<Clock>, mut things: Query<(&Spin, &mut Transform)>) {
    let dt = clock.step_duration().as_secs_f32();
    for (spin, mut transform) in &mut things {
        transform.rotation *= Quat::from_rotation_y(spin.0 * dt);
    }
}

let mut app = App::new();
app.add_plugins(MyGame);
let code = quasar::runtime::run_windowed(app, WindowedConfig::default())?;
```

The ECS is [`bevy_ecs`](https://docs.rs/bevy_ecs), re-exported as `quasar::ecs`:
queries, resources, commands, messages, observers and system ordering work as
they do in Bevy. The app, schedules and renderer around it are Quasar's own, so
Bevy plugins don't work.

A plugin is only added once, however many other plugins ask for it. If it needs
to see what all the others set up, implement `finish`, which runs after every
`build`. A plain `fn(&mut App)` is a plugin too.

## Schedules

Each frame runs these schedules in order:

| Schedule | Runs | Use it for |
|---|---|---|
| `InputSchedule` | Once per frame, first | Reading devices and the network |
| `PreTick`, `FixedTick`, `PostTick` | Once per tick: zero or more times per frame | The rules of the game. Physics runs in `PostTick` |
| `Frame` | Once per frame | Cameras, UI, anything that should follow the screen's refresh rate |
| `Extract`, `Render` | Once per frame | [Drawing with your own code](render-graph.md) |

`Startup` runs once before the first frame and `Shutdown` once at the end.
`OnEnter` and `OnExit` run when the game [changes its
state](whole-games.md#states).

There are a few more for special cases: `AfterTick` runs after each tick, when
physics and all commands are done. `FrozenTick` replaces the tick while the
clock is stopped. `Suspend` runs before the window is destroyed.

### Turning a schedule off

A server whose levels are empty, or whose only player paused, has nothing for physics to
do. `add_schedule_condition` stops a whole schedule while a condition is false, also the
systems that plugins added to it:

<!-- sample: #[derive(Resource)] struct InUse(bool); -->
```rust
app.add_schedule_condition(PostTick, |used: Res<InUse>| used.0);
```

The condition is an ordinary run condition, such as `in_state(Screen::Playing)`, and is looked
at once each time. While `PostTick` is off, physics stops and `GlobalTransform` stays as it
was. To pause the whole game, [stop the clock](#the-clock) instead. When a schedule runs again,
its systems see what changed since, but not messages and `RemovedComponents` that are gone by
then. The condition holds for the schedules in the table above and the special ones, not for
`OnEnter` and `OnExit`.

### Tick or frame?

Put a system in `FixedTick` if it changes the simulation: movement, damage,
timers, AI. It then behaves the same at 30 and at 240 frames per second. Things
moved in a tick are [drawn smoothly](components.md#smooth-movement) in between.

Use `Frame` for what only affects the picture. `FrameTime::delta` is the real
time since the last frame, and `Clock::shown` turns it into game time. In a tick,
use `Clock::step_duration`.

Input works in both. A key press reaches exactly one tick, even when several
frames pass without a tick or one frame runs several ticks. A message is also
kept until a tick has run, so systems in ticks and in `Frame` both see it.

### Order

Systems that don't use the same data run at the same time on several threads.
When the order matters, say so with `.chain()`, `.before()` or `.after()`:

<!-- sample: fn steer() {} fn walk() {} fn shoot() {} -->
```rust
app.add_systems(FixedTick, (steer, walk, shoot).chain());
```

`app.set_schedule_mode(FixedTick, ScheduleMode::Ordered)` runs all systems of a
schedule one after another, in the order they were added. Set it before you add
systems. A system that takes `&mut World` always runs alone.

## The clock

The `Clock` resource turns real time into ticks. `App::new` starts with 20 ticks
per second; the project templates set 60:

```rust
app.set_clock(Clock::new(60.0, 8));
```

The second number is the most ticks that one frame may run. When a frame takes
so long that more are due, the game slows down instead of falling further
behind. `set_backlog(Backlog::Keep)` makes it catch up in later frames, and
`Backlog::DropWhole` drops only whole ticks, which keeps the interpolation
steady after a hitch.

| Method | |
|---|---|
| `tick()`, `elapsed()` | Number of ticks so far, and the simulated time |
| `step_duration()` | The length of a tick in game time |
| `set_speed(0.5)` | Slow motion: ticks come half as often |
| `tick_interval()` | Real time between two ticks, at the current speed |
| `interpolation()` | How far this frame is between two ticks, from 0 to 1 |
| `freeze()`, `unfreeze()` | Stops and starts the simulation. Frames go on |
| `step(n)` | Runs `n` ticks while frozen |
| `sprint(n)` | Runs `n` ticks as fast as possible |

A different speed leaves the simulation as it is: every tick has the same length
in game time and the same result, and animations and particles keep up with it.
Sounds and the UI go on at their normal pace. In multiplayer each computer has
its own clock, so tell the players' games to change theirs too. `set_rate`, in
contrast, changes how much happens in one tick.

For a pause menu, use [`pause_in`](whole-games.md#pausing) instead of calling
`freeze` yourself.

To decide yourself how many ticks a frame runs, for a replay or a lockstep game,
insert a `FramePlanner`:

```rust
app.insert_resource(FramePlanner::new(|_: &Clock, _| TickPlan { ticks: 1, interpolation: 0.0 }));
```

## Running an app

### In a window

`run_windowed` opens a window and returns the exit code when it closes.
`WindowedConfig` sets the title, size and [frame pacing](windows.md). Systems
read `WindowSize` and `WindowState`, and ask for changes through
`WindowRequests`:

```rust
fn settings(input: Res<Input>, mut window: ResMut<WindowRequests>, mut exit: ResMut<AppExit>) {
    if input.0.pressed(Key::F11) {
        window.toggle_fullscreen();
    }
    if input.0.pressed(Key::F10) {
        exit.request(0); // the exit code
    }
}
```

`AppExit::fail(error)` ends the game with code 1, and `run_windowed` returns the
error.

### Without a window

`run_headless` runs the same app for tests, bots and CI. With a fixed frame time
the result doesn't depend on the speed of the computer:

```rust
use std::time::Duration;

let frame = Duration::from_millis(50);
let code = run_headless(app, HeadlessRun::fixed(100, frame)); // 100 frames
```

A test can also step an app directly and look at the world. `VirtualInput` plays
it:

```rust
app.init_resource::<VirtualInput>();
let command = "press KeyD".parse()?;
app.world_mut().resource_mut::<VirtualInput>().apply(&command);
VirtualInput::fill(app.world_mut());
app.frame(app.world().resource::<Clock>().step_duration());
```

`app.run_ticks(n)` runs ticks only, without frames or input.

### As a server

`run_server` is a loop without frames. It sleeps until the next tick, and uses
the time in between to run `BetweenTicks`, for work such as chunk generation:

```rust
app.set_role(Role::Server);
let code = run_server(app, ServerRun::default());
```

- `BetweenTicks` runs again as long as a system calls `BetweenTicksWork::more`
  and the `TickDeadline` hasn't passed.
- `ServerRun::idle_pause_after` stops ticking when the game has set `ServerIdle`
  for that long, for example because nobody is connected.
- A `PacingPolicy` in the `ServerPacing` resource replaces the rules for when to
  tick and what to do when the server falls behind.
- `ServerLoopStats` reports tick times and skipped ticks.

`ListenServer` runs a server on its own thread in the same process as the
client, so that neither slows the other down. It needs a second app and a
[network connection](networking.md) between the two. For a game made of
components, [`Multiplayer`](multiplayer.md) lets a player host without any of
this.

`Role` says whether the app is `Standalone` (the default), a `Client`, a
`Server` or `Listen`, a server with a local player. It changes nothing by
itself; plugins and your own systems read it with `is_server` and `is_client`.

### In your own loop

If your program already has a main loop, call the app from it:

```rust
use std::time::Duration;

app.startup();
while app.exit_requested().is_none() {
    app.frame(Duration::from_millis(16)); // the time since the last call
}
app.shutdown();
```

`begin_frame` and `end_frame` split a frame in two, and `fixed_tick` runs one
tick whatever the clock says. A game that only has ticks calls `step_tick`
instead, which also clears old messages. The example
[`own_loop`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-runtime/examples)
does this: `cargo run -p quasar-runtime --example own_loop`.

## Finding the game's files

A finished game has its assets beside the program, but `cargo run` starts it
from somewhere else. `game_dir` finds the folder in both cases. Give it a file
that is always there, and the folder of the source project:

```rust
let root = quasar::runtime::game_dir(
    "scenes/main.scene.json",
    concat!(env!("CARGO_MANIFEST_DIR"), "/.."),
);
let assets = root.join("assets");
```

## Threads

Systems run on a shared worker pool. The engine's background work, such as
loading and mesh building, uses a second pool, the `EngineJobs` resource, which
you can use for your own [jobs](jobs.md). By default the two share the
processor's cores. Call `quasar::runtime::init_worker_pool(n)` before the first
frame to set the number of threads for systems.

## Repeatable runs

Replays, lockstep multiplayer and some tests need two runs to give exactly the
same result. The `Determinism` plugin helps with that:

```rust
app.add_plugins(Determinism { seed: 42 })
    .hash_component::<Transform>();
```

- The tick schedules run in the order that systems were added.
- `RngStreams` gives each system its own random numbers from the seed, by name:
  `streams.get("weather")`.
- After every tick, the components and resources you named are hashed into the
  `TickJournal`. `first_divergence` compares two journals and says in which tick
  they differ and in which component. It keeps the last 72,000 ticks unless you
  give it another limit.

To hash a type of your own, implement `StableHash` for it.
[`check`](exact-games.md) compares two whole games in more detail, and
[Deterministic simulation](simulation.md) has replays and snapshots without the
ECS.

A query doesn't visit entities in a stable order: despawning one can change the
order of others. When the result depends on the order, use
[behaviours](behaviours.md) or an `EntityOrder`.

## Additions to the ECS

`quasar-ecs` adds a few things to `bevy_ecs`. All are in the prelude.

- **`EntityOrder<M>`** lists the entities that have an `InOrder<M>` marker, in
  the order they were added. `run_in_order` calls a function for each of them:

    ```rust
    struct Creatures; // names the list

    app.init_resource::<EntityOrder<Creatures>>();
    app.world_mut().spawn((Transform::IDENTITY, InOrder::<Creatures>::new()));
    app.add_systems(FixedTick, |world: &mut World| {
        run_in_order::<Creatures>(world, |world, entity| {
            world.get_mut::<Transform>(entity).unwrap().translation.x += 0.1;
        });
    });
    ```

    In a game with several [levels](whole-games.md) it lists the entities of
    all of them. `LevelOrders` keeps a list for each level.

- **`GameUuid`** is an ID that stays the same in saves, unlike `Entity`. Get a
  new one from the `Uuids` resource, which also finds the entity that has it.
- **`NetworkId`** is a small number that isn't used again within a session, from
  `NetworkIds`. `NetworkIds::reserve` gives a block of neighbouring numbers, for
  a thing made of parts or for another thread. If two entities have the same
  number, a lookup finds the first, and the other once that is gone.
- **States** are described in [Scenes, levels and saves](whole-games.md#states).

Quasar's own derive macros replace Bevy's, so a game doesn't need `bevy_ecs` in
its `Cargo.toml`.
