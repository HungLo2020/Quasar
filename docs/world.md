# World model and streaming (`quasar-world`)

`quasar-world` is the shared world model of the engine layer: levels
(dimensions, maps), cells, tickets, streaming and cell persistence. The core
needs nothing from the engine layer; feature `runtime` adds ECS streaming
sources and a plugin. The umbrella crate exposes it as feature `world`.

## Levels and cells

`Levels` is a runtime registry (`LevelDesc { name, cell_size, neighborhood }`),
ids in registration order. A `Cell` is an integer coordinate; the
neighborhood decides which axes it uses:

| Neighborhood | Axes | Neighbors | Typical use |
| --- | --- | --- | --- |
| `Columns` | x, z | 8 | Minecraft chunk columns |
| `Plane` | x, y | 8 | 2D tile maps |
| `Volume` | x, y, z | 26 | voxel sections, brush-world areas |

Steps are Chebyshev: diagonals cost one, as in Minecraft's chunk tracker.

## Tickets and levels

`DistanceGraph` holds tickets (`TicketKind`, cell, level, optional expiry in
ticks). A cell's level is the minimum over tickets of `ticket level + steps`;
lower is stronger, and levels above `max_level` are dropped. Adding a ticket
lowers levels outward; removing one clears the cells that depended on it and
re-propagates from the surviving border. `drain_changes` lists changed cells
in cell order. A property test checks the incremental updates against a full
recompute for all three neighborhoods.

`DistanceGraph::with_mode(neighborhood, max_level, UpdateMode::Deferred)`
queues ticket edits instead of propagating them. The game calls
`run(budget)` when it wants the work done (every tick, or a few hundred
cells per frame); it returns the unused budget, and `has_work` / `pending`
say what is left. Several edits between runs share one propagation. The
deferred order is defined: the classic incremental min-fixed-point graph,
with level buckets processed lowest first and FIFO inside a bucket, and a
raise that first writes "no level" and then re-queues the cell's computed
level (the `UpdateMode::Deferred` docs give every rule). Levels converge to
the same values as the immediate mode. `set_write_log(true)` records every
level write in the order it happened, intermediate ones included, for
`drain_writes`; a game that turns level changes into actions (creating
holders, scheduling generation) replays that log when its order matters.
`set_mode` switches modes after finishing queued work. A game that reads
only the write log calls `set_change_tracking(false)` to skip the net change
set `drain_changes` keeps.

Cells, their ticket levels and the deferred buckets live in one slot table
under a fast hash, with each bucket an intrusive list through the slots, so
moving a cell between buckets is O(1) and leaves nothing stale behind.
`cargo run --release -p quasar-world --example graph_benchmark` moves one
ticket 400 cells along a line (a player crossing chunk borders, max level
44, write log on) and compares the logged writes and the time with a
hand-written min-fixed-point graph (fast hash maps, an insertion-ordered set
per level). The writes are identical; on the cloud build box the deferred
graph takes about 0.6x the hand-written one's time at ticket level 22
(view about 12: 97 ms vs 162 ms for 616,800 writes, about 0.25 ms per border
crossing) and 0.4x at ticket level 2 (view about 32). Immediate mode is at
0.9x and 0.6x. The full checks run it with `--check`, which fails above
1.25x or on any differing write.

`StatusLadder` maps levels to a game's own statuses, for example "simulated"
up to level 31, "generated" up to 33 and "kept" up to 44.
`StreamConfig::new(neighborhood, load_level, margin)` wants cells at
`load_level` and below and keeps levels up to `load_level + margin` in the
graph.

## Streaming

`Streamer` wraps one level's graph. Cells at or below `load_level` are
wanted. `update(tick)` expires tickets and returns a `StreamPlan`:

* **unloads** first, weakest first: cells with no level, then highest level,
  then cell order;
* **loads** strongest first: lowest level, then cell order;
* both capped by `Budget` (`loads_per_update`, `unloads_per_update`,
  `max_in_flight`), and the resident set is kept within `max_cells` and
  `max_bytes`. The budget keeps the strongest wanted cells as a strict prefix,
  so over budget the farthest cells are evicted first and a cheap far cell
  never displaces a costly near one. Loads wait until evictions make room.

Loads are `Loading` until `complete(cell, bytes)` reports the real cost;
`fail(cell)` retries next update. The same ticket operations always produce
the same plans (tested by comparing full plan sequences).

## Persistence

`CellCodec` (bytes in and out; `JsonCodec<T>` provided) pairs with a
`CellStore` (`MemoryStore`, `DirStore` writing
`<root>/<level>/<x>.<y>.<z>.cell` atomically). `Persistence` combines them
with `save`, `load`, `load_or(generate)` and `save_all` (cell order). Games
with their own region formats or compressed voxel data supply their own codec
or store. `CellStore::sync` flushes a store's open files to disk. `CellStore::clear` removes a
whole level.

`RegionStore` packs many cells into one region file
(`<root>/<level>/r.<rx>.<ry>.<rz>.qreg`, 32 x 1 x 32 cells by default for
chunk columns), so a large streamed world is not hundreds of thousands of
small files. The format is Quasar's own; cell bytes come from the game's
codec, so compression stays the codec's choice. Writes are copy-on-write per
cell (new data goes to free sectors first, then the table entry moves), so a
crash mid-write leaves the old cell intact. Each cell keeps a last-write
timestamp, and a cell larger than `max_in_region` goes to its own overflow
file.

`StoreWorker` runs any `CellStore` on its own thread so loads and saves do
not stall the tick: `load` returns a `LoadHandle` at once (loads go before
queued writes), `save` and `delete` are queued and coalesced (a cell saved
many times between writes is written once), a load of a cell with a write
still waiting is answered from that write, `prefetch` warms cells ahead of
need, `flush` is a barrier for save points and shutdown, failed writes come
back through `take_errors`, and `stats` counts the work.

Encoding can move to the worker too. `save_with(level, cell, encode)` takes
a closure that builds the bytes on the worker thread, so the tick only hands
over a cheap snapshot. `save_value(level, cell, value, encode)` also keeps
the value: a load of that cell while the write waits comes back through
`LoadHandle::wait_loaded` / `try_take_loaded` as a `Loaded` whose
`value::<T>()` is the snapshot, so the game skips decoding what it just
encoded. Whichever side needs the bytes first (`Loaded::bytes`, the plain
`wait`, or the write itself) builds them, once.

`StoreWorker::with_options(store, name, WorkerOptions { coalesce,
loads_first })` changes the ordering. The default coalesces writes and puts
loads first. `WorkerOptions::ORDERED` (both off) applies every write in
submission order and keeps loads in line with the writes queued before
them, for a packed format whose file layout depends on the exact write
sequence. Read-your-writes still answers from the newest waiting write.

Games can read the store from their own threads too. `pending(level,
cell)` peeks at the newest write still waiting (or being written) without
queuing a load: `Some(Some(loaded))` is a waiting write, `Some(None)` a
waiting delete, `None` nothing waiting. The store sits behind a read-write
lock that the worker holds for writing while it writes, deletes, syncs or
runs a `with_store` job, so `read_now(level, cell)` (a waiting write, else
`CellStore::read` on the calling thread) never sees a write half done and
several prefetch threads read in parallel, each waiting at most for the
one store operation running. `read_with(|store| ..)` runs any read-only
closure the same way. Because of this, the store must be `Sync`.

## Runtime integration

With feature `runtime`, `WorldPlugin` adds the `WorldStreams` resource and
runs `update_streaming` in `TickEnd`. A `StreamingSource { level, radius }`
entity holds a ticket at the cell under its `GlobalTransform`; sources are
processed in entity order, and removed or despawned sources drop their
tickets. Game systems ordered after `update_streaming` read
`WorldStreams::plan(level)`, load and unload cells, and call
`streamer_mut(level).complete(..)`. Host-driven games call
`WorldStreams::update(&sources)` themselves.
