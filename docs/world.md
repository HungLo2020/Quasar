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

`StatusLadder` maps levels to a game's statuses. `minecraft_statuses()` gives
entity ticking (31 and below), block ticking (32), full (33) and inaccessible
(up to 44); `StreamConfig::minecraft()` matches it.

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
with region files or compressed voxel data supply their own codec or store.

## Runtime integration

With feature `runtime`, `WorldPlugin` adds the `WorldStreams` resource and
runs `update_streaming` in `TickEnd`. A `StreamingSource { level, radius }`
entity holds a ticket at the cell under its `GlobalTransform`; sources are
processed in entity order, and removed or despawned sources drop their
tickets. Game systems ordered after `update_streaming` read
`WorldStreams::plan(level)`, load and unload cells, and call
`streamer_mut(level).complete(..)`. Host-driven games call
`WorldStreams::update(&sources)` themselves.
