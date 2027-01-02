# World streaming

The `quasar-world` crate decides which parts of a large world to load and unload,
and stores those parts on disk. It works on a grid of cells and doesn't care what a
cell contains: a chunk of blocks, a tile of a map or a list of enemies.

[Block worlds](block-worlds.md), [tile worlds](tile-worlds.md) and [saved
games](whole-games.md) already load and save their surroundings through
components. Use this crate directly if you stream something of your own.

Turn on the `world` feature of `quasar`, or depend on `quasar-world`.

## Loading around a player

A `Streamer` holds *tickets*. Each one asks for the cells within some radius of a
cell. `update` compares them with what is loaded, and returns what to unload and
load:

<!-- sample: fn spawn_cell(_: quasar::world::Cell) -> u64 { 0 } fn despawn_cell(_: quasar::world::Cell) {} -->
```rust
use quasar::world::{Budget, Cell, Neighborhood, StreamConfig, Streamer, TicketKind};

// 32 is the largest radius a ticket can have; see "Tickets and levels" for the 2.
let mut config = StreamConfig::new(Neighborhood::Columns, 32, 2);
config.budget = Budget { loads_per_update: 4, unloads_per_update: 16, ..Budget::default() };
let mut streamer = Streamer::new(config);

// Keep 8 cells around the player loaded. Cells are 16 units wide.
let radius = 8;
let start = Cell::containing([0.0, 0.0, 0.0], 16.0, Neighborhood::Columns);
let ticket = streamer.add_source(TicketKind::new("player"), start, radius);

for tick in 0..100 {
    // When the player has moved to another cell:
    let here = Cell::column(tick as i32 / 10, 0);
    streamer.move_ticket(ticket, here, config.source_level(radius));

    let plan = streamer.update(tick);
    for cell in plan.unload {
        despawn_cell(cell);
    }
    for cell in plan.load {
        let bytes = spawn_cell(cell);
        streamer.complete(cell, bytes);
    }
}
```

A cell in `plan.load` counts as loading until you call `complete`, which can be many
ticks later if you load in the background. Pass the memory the cell uses, or 0 if you
don't limit memory. If loading failed, call `fail`, and the cell is planned again.

Loads come nearest first and unloads farthest first. The same tickets and
`complete` calls always give the same plan, so that replays of a [deterministic
simulation](simulation.md) stream alike.

The neighborhood decides which axes a `Cell` uses. Diagonal neighbors are one step
away, so the loaded area is a square or a cube.

| Neighborhood | Axes | For |
|---|---|---|
| `Columns` | x, z | 3D worlds loaded in full-height columns |
| `Plane` | x, y | 2D worlds |
| `Volume` | x, y, z | 3D worlds that also stream vertically |

### Limits

By default everything wanted is loaded at once. `Budget` limits that:

| Field | |
|---|---|
| `loads_per_update`, `unloads_per_update` | Work per call of `update` |
| `max_in_flight` | Cells that may be loading at the same time |
| `max_cells`, `max_bytes` | How much may be loaded in total. Beyond it, the farthest cells are left out or unloaded |
| `estimated_cell_bytes` | The size assumed for a cell until `complete` reports the real one |

`Streamer::stats` reports how many cells are wanted, loaded and over budget.

### Tickets and levels

A ticket has a *level*, a number where lower is stronger. A cell's level is that of
the best ticket plus the distance to it. The two numbers in `StreamConfig::new` are
the load level, up to which cells are loaded, and a margin of levels that are
tracked beyond that.

You only need levels for areas that do different things at different distances. For
example, simulate cells close to the player and just keep the terrain of the
outer ones. `StatusLadder` names the ranges:

```rust
use quasar::world::StatusLadder;

let ladder = StatusLadder::new([(24, "simulated"), (32, "loaded"), (34, "border")]);
assert_eq!(ladder.status(Some(20)), Some("simulated"));
```

Ask `Streamer::level` for a cell's level, or read `plan.changes` for those that
changed.

`TicketKind::expiring(name, ticks)` makes a ticket that removes itself, for example
to load the place a player is about to teleport to.

`DistanceGraph` is the part that computes levels, and works without a `Streamer`. If
many tickets move at once, create it with `UpdateMode::Deferred`: edits are then
queued, and `run(budget)` processes a limited number of cells per call.
`set_write_log` records every level change in order.

## Saving cells

`Persistence` combines a codec, which turns a cell into bytes, with a store, which
keeps them:

```rust
use quasar::world::{Cell, JsonCodec, Persistence, RegionStore};

let store = RegionStore::new("saves/world1");
let mut cells = Persistence::new(JsonCodec::<Vec<String>>::default(), store);

let cell = Cell::column(3, -2);
cells.save("overworld", cell, &vec!["chest".to_string()])?;
let loaded = cells.load_or("overworld", cell, |_| Vec::new())?;
```

`load_or` builds the cell with your function if it was never saved. The first
argument is the name of the level or dimension.

| Store | |
|---|---|
| `RegionStore` | Packs 32×32 cells into one file. Use it for worlds with many cells. A crash during a write leaves the old cell intact, and what was synced also survives a power cut |
| `DirStore` | One file per cell, easy to inspect. The same holds for crashes and power cuts |
| `MemoryStore` | For tests |

`JsonCodec` works for any `serde` type. Implement `CellCodec` for a compact or
compressed format; for chunks of blocks there is
[`ColumnCodec`](voxel.md#saving-and-sending-chunks). Implement `CellStore` to read an
existing save format. A `RegionStore` for cells that stream vertically needs a
`RegionShape` with more than one layer, given to `with_shape`. A shape can't
change once files exist.

### In the background

`StoreWorker` runs any store on a thread of its own, so that disk access doesn't stall
the game:

```rust
use quasar::world::{Cell, RegionStore, StoreWorker};

let worker = StoreWorker::new(RegionStore::new("saves/world1"))?;
let cell = Cell::column(3, -2);

let blocks = vec![1u8; 4096];
worker.save_with("overworld", cell, move || blocks); // encoded on the worker thread
let handle = worker.load("overworld", cell);

// In a later tick:
if let Some(result) = handle.try_take() {
    let bytes = result?; // None if the cell was never saved
}

// When the player saves or quits:
worker.flush()?;
```

- A load sees what was saved last, even if that hasn't reached the disk yet or couldn't.
- Saving the same cell again before it is written replaces the waiting write. Loads go
  before writes. Use `WorkerOptions::ORDERED` if the store needs every write in order.
- `flush` waits for what was saved before it, and not for what other threads go on to load
  and save meanwhile. Loads go before saves, but for one save after every few loads, so a
  world that is always loading is also saved.
- A successful `flush`, or `sync` on the store itself, makes completed operations durable
  when the store and filesystem support the necessary barriers. Windows and some network
  drives decide themselves when a new file's name is on the disk, so there the last
  files can still be missing.
- A write or delete that fails, on a full disk for example, is kept in memory: the newest
  one of each cell. Every `flush` tries them again, and so does `retry_failed`, which
  doesn't wait. `failed_writes` lists them and `forget_failed` gives them up. When the
  worker is dropped it tries a last time, so `flush` first and tell the player if that
  fails.
- `take_errors` says what went wrong since the last call. An error of the store's `sync`
  is about all of it and has an empty level name. `flush` returns the first error that
  you haven't taken yet, also if it has worked since. An error during the `flush` itself
  is always in its result, even if another thread takes it first.
- `save_value` keeps the value too, so loading it back soon needs no decoding.
- `prefetch` starts loading many cells. `read_now` reads on the calling thread and can
  be used from several threads at once.
- Dropping the worker writes everything that is waiting.
