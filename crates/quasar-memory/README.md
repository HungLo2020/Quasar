# quasar-memory

Optional memory tools for Quasar games.

Nothing here replaces the global allocator unless a game opts in, and
everything but `CountingAllocator` is safe Rust.

* `Pool`: a generational slot pool. `Handle`s are small `Copy`
  values; a handle to a removed slot never reaches the slot's next
  occupant (`Pool::get` returns `None`).
* `Arena`: values that live until the next `Arena::reset` (a frame,
  a level). Resetting invalidates every `ArenaIndex` at once, keeping
  the storage.
* `VecPool`: reusable `Vec<T>` scratch buffers, so per-frame lists stop
  allocating once warmed up.
* `MemoryBudget`: named byte budgets with current and peak use,
  thread-safe, with RAII `BudgetCharge`s and over-budget reports.
* `CountingAllocator` (feature `counting-alloc`): wraps the system
  allocator and counts live and peak heap bytes, for budget checks.

When to use which is measured in `docs/memory.md`
(`cargo run --release -p quasar-memory --example memory_benchmark`):
plain `Vec` and `Box` win more often than one might expect.

## Using it

```toml
[dependencies]
quasar-memory = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `memory` feature (`quasar::memory`).

Guide: [Memory tools](../../docs/memory.md). All crates: [docs/crates.md](../../docs/crates.md).
