# quasar-core

Small building blocks that need no window and no other part of Quasar.

```rust
use quasar_core::{FixedStep, Rng};
use std::time::Duration;

let mut clock = FixedStep::new(60.0, 8)?; // ticks per second, most ticks per frame
let mut rng = Rng::seed_from_u64(42);
clock.advance(Duration::from_millis(50));
while clock.take_tick() {
    println!("tick, rolled {}", rng.range_u32(1..7));
}
```

```toml
quasar-core = { git = "https://github.com/HungLo2020/Quasar" }
```

- `FixedStep` turns frame times into ticks at a fixed rate.
- `Rng` gives the same numbers for the same seed on every machine. `noise` makes smooth
  random terrain and textures, and `hash` has fast hash maps.
- `OrderedMap` and `OrderedSet` iterate in insertion order, for simulations that must
  repeat exactly.
- `HitStop` and `Trauma` pause the action and shake the camera when something hits.
- `Viewport` fits a picture of a fixed size into a window.

The feature `serde` makes `Rng` serializable.

Guides: [App runner](../../docs/app-runner.md) for timing and effects,
[Simulation](../../docs/simulation.md) for exact replays
