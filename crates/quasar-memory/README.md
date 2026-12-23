# quasar-memory

Optional memory tools: small handles to objects that come and go, reusable buffers, and
limits on how much memory a part of the game may use.

```rust
use quasar_memory::{MemoryBudget, Pool};

let mut sounds = Pool::new();
let shot = sounds.insert("shot.ogg");
sounds.remove(shot);
assert_eq!(sounds.get(shot), None);

let budget = MemoryBudget::new();
budget.set_limit("meshes", 64 << 20);
let charge = budget.try_charge("meshes", 3 << 20)?; // given back when dropped
```

```toml
quasar-memory = { git = "https://github.com/HungLo2020/Quasar" }
```

The feature `counting-alloc` adds a global allocator that counts allocations, for tests and
benchmarks.

Guide: [Memory tools](../../docs/memory.md)
