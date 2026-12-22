# quasar-world

Quasar's shared world model.

* `cell`: cells, neighborhoods and the level (dimension) registry.
* `graph`: tickets and level-based distance propagation (player,
  forced and expiring tickets; games map levels to their own statuses),
  immediate or deferred with a work budget, plus an ordered write log
  (`examples/graph_benchmark.rs` keeps it at least as fast as a
  hand-written graph).
* `stream`: deterministic load and unload plans under per-update,
  in-flight and memory budgets, with level-to-status ladders.
* `store`: cell codecs and stores (memory, or a directory with an
  extension of your choice) for save and load.
* `region`: a packed store with many cells per container file.
* `worker`: background IO for any store (coalesced or ordered writes,
  encoding on the worker, typed read-your-writes, peeking at waiting
  writes, parallel reads on the caller's threads, flush).
* `runtime` (feature `runtime`): `runtime::WorldStreams`
  and `runtime::StreamingSource` for quasar-runtime
  apps.

Everything except the `runtime` module works without the engine layer.

## Using it

```toml
[dependencies]
quasar-world = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `world` feature (`quasar::world`).

Guide: [World model](../../docs/world.md). All crates: [docs/crates.md](../../docs/crates.md).
