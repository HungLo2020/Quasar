# quasar-ecs

The entity component system of [Quasar](../../README.md). It re-exports
[`bevy_ecs`](https://docs.rs/bevy_ecs) at a pinned version, so queries,
commands, observers and relationships work as they do in Bevy, and adds:

- `states`: a stack of game states, with `OnEnter`, `OnExit` and `in_state`
- `order`: entity lists and updates that keep their insertion order
- `ids`: network IDs and UUIDs that are never reused within a session
- `slots`: pools with a fixed number of numbered slots

```rust
use quasar_ecs::prelude::*;

#[derive(Component)]
struct Health(u32);

let mut world = World::new();
let player = world.spawn(Health(10)).id();
assert_eq!(world.get::<Health>(player).unwrap().0, 10);
```

```toml
quasar-ecs = { git = "https://github.com/HungLo2020/Quasar" }
```

Guide: [Apps and schedules](../../docs/runtime.md)
