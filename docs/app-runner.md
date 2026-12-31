# App runner

`quasar-app` opens a window and runs a game loop without the ECS. You implement
a trait, and the runner calls you for input, fixed ticks, drawing and shutdown.
Use it for a game with its own architecture, or for a [desktop
program](desktop-programs.md). A game made of [components](components.md) uses
`quasar::runtime::run_windowed`, which is built on the same runner; see [Apps and
schedules](runtime.md).

```toml
[dependencies]
quasar-app = { git = "https://github.com/HungLo2020/Quasar" }
quasar-input = { git = "https://github.com/HungLo2020/Quasar" }
quasar-window = { git = "https://github.com/HungLo2020/Quasar" }
```

```rust
use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, run};
use quasar_input::Key;
use quasar_window::WindowConfig;

#[derive(Default)]
struct Game {
    x: f64,
}

impl Application for Game {
    type Error = std::io::Error;

    fn tick(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        if context.input.pressed(Key::Escape) {
            return Ok(Flow::Exit);
        }
        if context.input.held(Key::KeyD) {
            self.x += 0.1;
        }
        Ok(Flow::Continue)
    }

    fn render(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        // Draw with context.size and context.interpolation.
        Ok(Flow::Continue)
    }
}

impl DesktopApplication for Game {}

run(Game::default(), AppConfig::for_window(WindowConfig {
    title: "My game".into(),
    application_id: "my-game".into(),
    ..Default::default()
}))?;
```

The runner has no renderer. Create one in `resumed` from
`context.window.unwrap().shared_native()`, for example with the [2D](rendering-2d.md)
or [3D renderer](render-3d-library.md).

To read the game's state after the loop ends, pass it by reference:
`run(&mut game, config)`.

## Callbacks

Every method has a default that does nothing, so implement only what you need.

| `Application` | Called | Use it for |
|---|---|---|
| `setup` | Once, when the first window exists | Loading, audio, everything that doesn't belong to the window |
| `frame_update` | Once per frame, before the ticks | UI, cameras, networking |
| `tick` | Zero or more times per frame, at a fixed rate | The simulation |
| `render` | At most once per frame, after the ticks | Drawing. Skipped while the window is minimized |
| `suspended` | Before the window is destroyed | Releasing the renderer |
| `shutdown` | Once, at the end, also after an error | Saving |

| `DesktopApplication` | Called |
|---|---|
| `configure_window` | After each window is created, before `setup` and `resumed`. Set input bindings here |
| `resumed` | After `setup`, and again whenever the window is recreated. Create the renderer here |
| `close_requested` | When the player closes the window. Return `false` to keep it open, for example to ask about unsaved work |
| `window_event`, `device_event` | For every raw winit event |
| `take_bindings` | After each frame. Return new input bindings once to install them |

A callback that returns an error ends the loop, and `run` returns the error.
`Flow::Exit` ends it normally. Both still call `shutdown`.

## Input

`context.input` is a snapshot of the input for this frame, shared by
`frame_update`, the ticks and `render`. It has the same methods as in a component
game; see [Input](input.md).

- A key press reaches exactly one tick. If no tick is due in the frame where it
  happens, it waits for the next one.
- UI in `frame_update` can claim input before the ticks see it:
  `consume_action`, `consume_button`, `consume_pointer`, `consume_keyboard`,
  `consume_text`, `consume_all` and others.
- When the window loses focus, all keys are released.

`quasar_ui::from_frame_input` turns the snapshot into input for the [UI
library](ui.md).

## Ticks and frames

By default `tick` runs 60 times a second, whatever the frame rate. Between ticks,
`context.interpolation` says how far the next one is, from 0 to 1, so `render` can
blend the last two states.

`AppConfig` controls the timing:

| Field | Default | |
|---|---|---|
| `timing` | `Fixed`, 60 Hz, at most 8 ticks per frame | `TimingConfig::Fixed(FixedStepConfig)`, or `Variable` for no ticks at all |
| `render` | `EveryFrame` | `AfterTick`, or `Manual` to draw only after `context.request_redraw()` |
| `pacing` | `Wait` | `Poll` runs frames as fast as possible; `Idle` sleeps until something happens |
| `frame_interval` | none | A minimum time between frames, for a frame rate limit |
| `max_frame_wait` | 16 ms | The longest sleep with `Wait` |

`context.set_frame_interval(interval)` changes the limit while the program runs,
for an option in the menu or a lower rate in the background. `None` is no limit.

`context.timing` has frame and tick numbers, the simulated time, and how much time
was dropped because the game fell behind.

To pause, return `Flow::Deferred` from `tick`. The tick then doesn't count, no
backlog builds up, and `frame_update` and `render` keep running. The game also
keeps ticking while its window is in the background; check `context.focused` if it
should pause there.

## Desktop programs

`AppConfig::for_program(window)` sets the runner up for a tool or a launcher: no
ticks, drawing on request, and no CPU use while nothing happens. A frame runs when
the window gets an event, when a time you asked for with
`context.wake_after(duration)` arrives, or when another thread wakes it:

```rust
use quasar_app::{AppContext, Application, Flow};
use std::sync::mpsc::{Receiver, channel};

struct Search {
    results: Option<Receiver<Vec<String>>>,
    found: Vec<String>,
}

impl Application for Search {
    type Error = std::io::Error;

    fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), Self::Error> {
        let (send, receive) = channel();
        self.results = Some(receive);
        let wake = context.wake_handle();
        std::thread::spawn(move || {
            let _ = send.send(vec!["notes.txt".to_owned()]); // slow work
            wake.wake(); // after the result is in place
        });
        Ok(())
    }

    fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        if let Some(found) = self.results.as_ref().and_then(|r| r.try_recv().ok()) {
            self.found = found;
            context.request_redraw();
        }
        Ok(Flow::Continue)
    }
}
```

`wake_after` asks for one frame. For a repeating timer, ask again in that frame.
After a long sleep `context.elapsed` is just as long, so clamp it before you
advance an animation.

## More windows

`context.open_window(config)` opens another window at the start of the next frame
and returns its `WindowKey`.

- `window_opened(context, key)` is called when it exists. Create its surface there
  from `context.secondary_window(key)`.
- `context.window_input(key)` is its input for the frame. It uses the main window's
  bindings.
- `window_close_requested(context, key)` is called when the person closes it. Return
  `false` to keep it open, for example to ask about unsaved work, and call
  `context.close_window(key)` after the answer.
- `window_closing(context, key)` is called before it closes, whether by
  `context.close_window(key)`, by the person or because the program ends. Release its
  surface there. This can't be refused, and only the person closing the window asks
  first, so save what matters before the program ends.

Secondary windows share the main window's frames. Draw them in the same `render`.
Closing the main window ends the program. In
[Desktop Notes](https://github.com/HungLo2020/Quasar/tree/main/examples/desktop-notes)
a note in its own window asks whether to save it:

![A note in a window of its own, with a dialog that asks whether to save it](assets/note-window.png)

## Running without a window

`run_headless` runs the same type for a fixed number of ticks, with no window, no
input and no `render`. Use it in tests, benchmarks and replays:

```rust
use quasar_app::{AppContext, Application, Flow, HeadlessConfig, run_headless};

#[derive(Default)]
struct Game {
    ticks: u64,
}

impl Application for Game {
    type Error = std::io::Error;
    fn tick(&mut self, _: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        self.ticks += 1;
        Ok(Flow::Continue)
    }
}

let mut game = Game::default();
run_headless(&mut game, HeadlessConfig { ticks: 600, ..Default::default() })?;
assert_eq!(game.ticks, 600);
```

For a program that never opens a window, turn off the `desktop` feature. That
removes winit from the build. The feature `accesskit` connects the window to screen
readers; see [UI library](ui.md).

## Fixed steps in your own loop

If you run winit or another loop yourself, `quasar_core::FixedStep` is the clock
that the runner uses:

<!-- sample: let running = false; -->
```rust
use quasar_core::FixedStep;
use std::time::Instant;

let mut clock = FixedStep::new(60.0, 8)?; // Hz, most ticks per frame
let mut last = Instant::now();
while running {
    let now = Instant::now();
    clock.advance(now - last);
    last = now;
    while clock.take_tick() {
        // simulate clock.step()
    }
    let blend = clock.interpolation();
    // draw
}
```

Call `reset` when the game resumes from a pause. If a frame would need more than
the maximum number of ticks, the extra time is dropped and the game slows down.
`FixedStep::with_config` changes that: `BacklogPolicy::Preserve` keeps the extra
time for later frames, and `max_elapsed` limits how long a single frame counts.
With `Preserve`, set `max_elapsed` too, or a game that is always too slow falls
further behind forever. `advance_with_report` returns how much time was dropped.

`cargo run -p quasar-runtime --example own_loop` shows a loop of your own around
an ECS app.

## Camera shake

`quasar_core::feel` shakes the camera for hits and explosions. It works in any game,
also in one made of components (feature `core`).

```rust
use quasar_core::feel::{Trauma, TraumaSettings};

let mut shake = Trauma::new(TraumaSettings::default(), 7);

// On a big hit:
shake.add(0.6);

// Each frame:
shake.update(1.0 / 60.0);
let offset = shake.offset();       // add to the camera position
let [yaw, pitch, roll] = shake.angles();
```

Trauma runs from 0 to 1 and fades by itself. The shake grows with its square, so
small hits stay subtle. `set_scale(0.0)` turns it off, for an accessibility option.

## Random numbers and noise

`quasar_core::Rng` is a seeded generator that gives the same numbers on every
platform and in every version of Quasar. `quasar_core::noise` has hashes of
coordinates, and value and Perlin noise with octaves:

```rust
use quasar_core::Rng;
use quasar_core::noise::{Fractal, Noise, hash2, unit_f32};

let mut rng = Rng::seed_from_u64(42);
let roll = rng.range_u32(1..7);
let mut loot = rng.split(); // an independent stream

let height = Noise::new(42).fbm2(10.5, 3.25, Fractal::new(0.05, 4)); // -1 to 1
let tint = unit_f32(hash2(7, 12, -3)); // 0 to 1, always the same for this cell
```

`Rng` also has `chance`, `pick`, `shuffle` and weighted choice. For replays and
rollback, see [Deterministic simulation](simulation.md).

## Limits

- `run` returns when the window closes and can be called once per process.
- The runner doesn't recover from a lost GPU device.
