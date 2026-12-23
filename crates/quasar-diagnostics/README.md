# quasar-diagnostics

Structured logging without a global logger: create a `Diagnostics` value, choose where its
records go and pass it around.

```rust
use quasar_diagnostics::{Diagnostics, Field, Level};

let log = Diagnostics::stderr(Level::Info);
log.event_with(Level::Info, "assets", "loaded", [Field::new("files", 12_u64)]);

let span = log.span("world", "generate");
// Do the work.
span.finish(); // logs how long it took
```

```toml
quasar-diagnostics = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | |
|---|---|
| `timing` | `FrameTimer`, which measures the time between frames |
| `serde` | Serializable records |

Guide: [Logging](../../docs/diagnostics.md)
