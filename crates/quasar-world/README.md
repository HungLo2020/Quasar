# quasar-world

World streaming for [Quasar](../../README.md): which cells of a large world to load and
unload around players, within limits on work and memory, and stores that save cells to
disk on a background thread. A cell can hold anything.

```rust
use quasar_world::{Cell, Neighborhood, StreamConfig, Streamer, TicketKind};

let config = StreamConfig::new(Neighborhood::Columns, 32, 2);
let mut streamer = Streamer::new(config);
let player = streamer.add_source(TicketKind::new("player"), Cell::column(0, 0), 4);

let plan = streamer.update(0);
assert_eq!(plan.load.len(), 9 * 9); // nearest first
for cell in plan.load {
    // Load it, then report how many bytes it takes.
    streamer.complete(cell, 0);
}

streamer.move_ticket(player, Cell::column(1, 0), config.source_level(4));
let plan = streamer.update(1);
assert_eq!((plan.load.len(), plan.unload.len()), (9, 9));
```

```toml
quasar-world = { git = "https://github.com/HungLo2020/Quasar" }
```

Block worlds, tile worlds and saved games use it through their components.

Guide: [World streaming](../../docs/world.md)
