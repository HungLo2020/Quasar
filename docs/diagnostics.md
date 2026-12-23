# Logging

`quasar-diagnostics` writes structured log records: messages, errors with their causes,
and how long something took. There is no global logger. You create a `Diagnostics` value,
say where its records go, and pass clones of it to whatever should log. In `quasar`, turn
on the feature `diagnostics`.

To see how much time the parts of a frame take, use [profiling](profiling.md) instead.

## Logging from a game

Put the logger in a resource:

```rust
use quasar::diagnostics::{Diagnostics, Field, Level};

#[derive(Resource, Clone)]
struct Log(Diagnostics);

app.insert_resource(Log(Diagnostics::stderr(Level::Info)));

fn log_spawns(log: Res<Log>, spawned: Query<&Transform, Added<Character>>) {
    for transform in &spawned {
        let height = Field::new("height", f64::from(transform.translation.y));
        log.0.event_with(Level::Info, "characters", "spawned", [height]);
    }
}
app.add_systems(FixedTick, log_spawns);
```

Every record has a level, a target (the part of the program it comes from), a name and any
number of fields. The methods `trace`, `debug`, `info`, `warn` and `error` write one
without fields. `stderr` prints a line for each record:

```text
1767225600000000000 info characters: spawned height=2.5
```

The number is the time in nanoseconds since 1970. Records below the level are dropped
before they are built. `Level` parses from text, so
`options.log_level.as_deref().unwrap_or("info").parse::<Level>()` works with the
[command-line option](configuration.md#command-line-options) `--log-level`.

Quasar's components don't use this log. They print problems such as a missing picture to
stderr.

## Errors and durations

`failure` logs an error and the chain of errors that caused it. A span measures time until it is
dropped or finished:

```rust
use quasar_diagnostics::{Diagnostics, Level};

let log = Diagnostics::stderr(Level::Info);

let span = log.span("world", "generate").field("chunks", 64_u64);
// Do the work.
span.finish();

if let Err(error) = std::fs::read("save.dat") {
    log.failure("save", "read", &error);
}
```

`counter(name)` and `gauge(name)` make a number that several threads can change. They are
not logged by themselves: read them with `get` where you show them.

## Where records go

`Diagnostics::new` takes a sink:

| Sink | |
|---|---|
| `TextSink::new(writer)` | Text lines, to a file for example |
| `MemorySink::new(256)` | The last 256 records, for an overlay, a crash report or a test |
| `CallbackSink(function)` | Calls your function with each record |
| `NullSink` | Nothing |

```rust
use quasar_diagnostics::{Diagnostics, MemorySink};
use std::sync::Arc;

let recent = Arc::new(MemorySink::new(256));
let log = Diagnostics::new(recent.clone());
log.info("game", "started");
assert_eq!(recent.records()[0].name, "started");
```

For JSON or another format, implement the `Sink` trait. The feature `serde` makes `Record`
serializable. `Diagnostics::disabled()` drops everything, for code that needs a logger when
you don't want one.

`Diagnostics::with_config` sets the levels and limits. By default a record has at most 32
fields of 256 characters each. Longer ones are cut, so that broken data can't fill the log.

## Logs from Quasar's libraries

If you use the libraries without components, some of them can log to the same place. Turn on
their `diagnostics` feature and give them a clone:

| Library | Method |
|---|---|
| `quasar-window`, `quasar-input` (`GamepadHub`), `quasar-assets` (`AssetServer`), `quasar-audio` | `set_diagnostics(Some(log))` |
| `quasar-render-3d` renderers | `set_diagnostics(log)` |
| `quasar-jobs` | `JobPool::with_diagnostics(config, log)` |

## Frame times

With the feature `timing`, `FrameTimer` measures the time between frames. Call
`begin_frame` once per frame and read the shortest, longest and average time from `stats`.
