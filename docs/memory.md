# Memory tools

Most games need nothing from this page: `Vec`, `Box` and the standard allocator are fast.
`quasar-memory` helps in a few specific cases. You want small handles to objects that come
and go, buffers of several megabytes that are filled every frame, or a limit on how much
memory textures or meshes may use. The crate has no dependencies and works with or without
components.

## Handles to objects

A `Pool` stores values and gives a small, copyable `Handle` for each. When a value has been
removed, its old handles return `None`, even if something else now uses the same place:

```rust
use quasar_memory::Pool;

let mut sounds = Pool::new();
let shot = sounds.insert("shot.ogg");
sounds.remove(shot);
let step = sounds.insert("step.ogg");

assert_eq!(sounds.get(shot), None);
assert_eq!(sounds.get(step), Some(&"step.ogg"));
```

Finding a value takes about a tenth of the time of a `HashMap` with ids as keys. In a
component game, entities already work this way, so use a pool for things that aren't
entities. `Pool::with_limit` sets a maximum, and `try_insert` hands the value back when the
pool is full.

## Reusing buffers

If a system fills a list every frame, keep the `Vec` in a `Local` or a resource and `clear`
it. That is as fast as anything here. Two types help when it isn't enough:

- **`VecPool`** hands out empty `Vec`s that return to it when dropped. Use it when several
  threads need large buffers at once. `VecPool::<u8>::new(8, 1 << 20)` keeps up to 8
  buffers and drops those that have grown past a million elements.
- **`Arena`** holds values that all go away together, at the end of a frame or a level.
  `alloc` returns an index, and `reset` drops all values and makes old indices return
  `None`.

Reusing a buffer pays off from about a megabyte. For smaller ones, a new `Vec` each frame
is nearly as fast. To measure it on your machine, run
`cargo run --release -p quasar-memory --example memory_benchmark`.

## Budgets

`MemoryBudget` counts how much memory each part of a game uses. You tell it about large
allocations:

```rust
use quasar_memory::MemoryBudget;

let budget = MemoryBudget::new();
budget.set_limit("meshes", 64 << 20);

let charge = budget.try_charge("meshes", 3 << 20)?;
assert_eq!(budget.current("meshes"), 3 << 20);
println!("{}", budget.report().to_text());

drop(charge); // gives the 3 MiB back
```

Store the charge next to the data that it stands for, so both go away together. `resize`
changes it. `try_charge` fails when the limit would be exceeded. `charge` always succeeds
and counts the overrun in the report, which also has the highest use so far.

Clones of a budget share their numbers, also between threads. Charge whole meshes, textures
and sounds rather than small objects. If you charge very often, get the category once with
`category_handle`.

## Measuring the heap

`CountingAllocator` (feature `counting-alloc`) counts every allocation of the program. Use
it in a test or a benchmark, to find out whether a frame allocates:

```rust
use quasar_memory::CountingAllocator;

#[global_allocator]
static HEAP: CountingAllocator = CountingAllocator::new();

let before = HEAP.stats().allocations;
let list = vec![1, 2, 3];
println!("{} allocations, {} bytes in use", HEAP.stats().allocations - before, HEAP.stats().live_bytes);
```

`reset_peak` starts a new measurement of `peak_bytes`.
