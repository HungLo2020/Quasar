# quasar-ecs

Quasar's entity component system.

`quasar-ecs` is a thin facade over standalone `bevy_ecs` (pinned to an
exact version), the same way `vulkanic-gal` wraps wgpu: games write
`quasar_ecs::*` (or `quasar::ecs::*`) and never name `bevy_ecs`, so a Bevy
upgrade is one Quasar release. Bevy's world, queries, schedules, change
detection, observers, hooks and relationships are available unchanged
through the re-exported modules below.

On top of that, Quasar adds what parity simulations need and no ECS keeps
on its own (see `docs/engine-layer.md`):

* `order`: insertion-ordered entity lists that never reorder when other
  entities despawn, and an entity-major ordered walk
  (`order::run_in_order`) where each entity's whole update runs before
  the next entity's, as in Minecraft's `EntityTickList` or the IW engine's
  `G_RunFrame`.
* `ids`: game IDs (sequential network IDs, UUIDs) that are never
  recycled within a session, unlike ECS entity handles.
* `slots`: fixed-capacity slot pools with stable slot numbers and
  slot-order iteration, like Black Ops' `gentities`.
* `states`: what the game is doing (in a menu, playing, paused), with states
  that lie on top of each other, `OnEnter`, `OnExit` and `in_state`
  ([guide](../../docs/whole-games.md#states)).

```rust
use quasar_ecs::prelude::*;

#[derive(Component)]
struct Health(u32);

let mut world = World::new();
let e = world.spawn(Health(10)).id();
assert_eq!(world.get::<Health>(e).unwrap().0, 10);
```

## Using it

```toml
[dependencies]
quasar-ecs = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release.

Guide: [ECS benchmark](../../docs/benchmarks/ecs.md). All crates: [docs/crates.md](../../docs/crates.md).
