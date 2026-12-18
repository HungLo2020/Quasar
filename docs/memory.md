# Memory tools

`quasar-memory` is optional and has no dependencies. It never replaces the
global allocator unless a game installs `CountingAllocator` itself, and
everything except that allocator is safe Rust (`#![deny(unsafe_code)]`).

## What is in it

| Type | Use it for | Lifetime and invalidation |
|---|---|---|
| `Pool<T>` | Objects referenced by small `Copy` handles: entities, GPU resource tables, network IDs, sounds | A `Handle` resolves until its value is removed. Removal bumps the slot's generation, so the handle (and every copy) returns `None` from `get` forever, even after the slot is reused. A slot whose generation would wrap is retired, never reused. `clear` and `retain` invalidate the removed handles the same way. |
| `Arena<T>` | Values that live for a frame or a level | `ArenaIndex` is valid until `reset`. `reset` drops every value and starts a new epoch; indices from older epochs return `None`. Storage is kept; `reset_and_shrink` trims it after a spike. |
| `VecPool<T>` | Scratch `Vec`s taken and dropped every frame, from any thread | A `PooledVec` goes back to the pool, cleared, when dropped. Buffers grown past `max_capacity`, or beyond `max_idle` idle buffers, are dropped so a spike does not pin memory. |
| `MemoryBudget` | Named byte budgets (textures, chunk meshes, audio) with peaks and refusals | `try_charge` refuses past the limit; `charge` always succeeds and counts an overrun. A `BudgetCharge` gives its bytes back on drop and can `resize`. Clones share state across threads. `category_handle` skips the name lookup on hot paths. |
| `CountingAllocator` (feature `counting-alloc`) | Measuring live and peak heap in tests, benchmarks and budget checks | Install with `#[global_allocator]` in a binary. It forwards every call unchanged to the system allocator and counts with relaxed atomics. |

```rust
use quasar_memory::{Pool, MemoryBudget};

let mut sounds = Pool::with_limit(256);
let shot = sounds.insert("shot.ogg");
sounds.remove(shot);
let next = sounds.insert("step.ogg");   // may reuse the slot
assert_eq!(sounds.get(shot), None);     // never the new value

let budget = MemoryBudget::new();
budget.set_limit("meshes", 64 << 20);
let mesh = budget.try_charge("meshes", 3 << 20)?; // released on drop
```

Tests cover stale handles after reuse, generation wrap-around, limits,
`clear` and `retain`, a randomized check against a map model (20 seeds,
5000 operations each), arena epochs, `VecPool` reuse across 8 threads,
budgets under 8 concurrent threads (never above the limit, every byte
returned), overruns and resizes, and the counting allocator.

## Measurements

`cargo run --release -p quasar-memory --example memory_benchmark`
(4-core Xeon at 2.1 GHz, glibc malloc, 64-byte payloads; nanoseconds per
operation, noisy to about 20% between runs):

| case | ns per op |
|---|---|
| Pool insert+remove churn | 11.2 |
| Box<T> drop+allocate churn | 12.2 |
| HashMap<u64, T> remove+insert churn | 47.5 |
| Pool get by handle | 1.2 |
| HashMap get by key | 11.0 |
| Arena alloc, reset per frame (2k items) | 3.8 |
| new Vec per frame (2k items) | 4.1 |
| one Vec cleared per frame (2k items) | 3.9 |
| VecPool take per frame (2k items) | 4.0 |
| new Vec per frame, 200k items | 5.4 |
| Arena reset per frame, 200k items | 4.0 |
| VecPool take per frame, 200k items | 4.0 |
| MemoryBudget try_charge+drop | 71.3 |
| BudgetCategory try_charge+drop | 34.8 |

## Recommendations

* **Handles: use `Pool` instead of `HashMap<id, T>`.** Lookups are about 9x
  faster and churn about 4x faster, and stale handles are caught.
* **Owned objects without handles: keep `Box`/`Vec`.** Pool churn and
  `Box` churn are within noise of each other (0.8x to 1.1x between runs);
  a pool only pays off when something else needs the handle.
* **Small per-frame lists: keep a `Vec` and `clear` it.** For lists of a
  few thousand items, `Arena`, `VecPool` and a fresh `Vec` are all within
  about 7%: the allocator already reuses the memory.
* **Large per-frame lists (megabytes): reuse the buffer** (`Arena`,
  `VecPool`, or one `Vec` cleared each frame). Past the allocator's mmap
  threshold a fresh `Vec` maps and unmaps pages every frame; reuse was
  about 1.35x faster at 12.8 MB. Use `VecPool` when the lists are taken
  on several threads.
* **Budgets: charge coarse allocations** (a chunk mesh, a texture, an
  audio buffer), not every object; a charge costs 35 to 70 ns.
