# ECS benchmark

Source: `tools/ecs-bench` (standalone, not a workspace member). Tracking
issue: #68. Decision it informs: decision 1 in `docs/engine-layer.md`.

```sh
cd tools/ecs-bench
cargo run --release                     # quasar-ecs, plain records, MattMC-shaped tick
cargo run --release --features compare  # plus hecs 0.11.4, shipyard 0.11.5, flecs_ecs 0.2.2
```

Machine: cloud VM, 4-core Xeon at 2.1 GHz, Rust 1.97, release build, median
of 21 runs. Numbers on a shared VM move by about 20% between runs; compare
rows within one run, and repeat on a desktop before relying on absolutes.

## Generic: 50,000 entities, four archetypes, 1 in 7 replaced

| Library | Linear pass (ns/entity) | Tick-order pass (ns/entity) | Despawn and respawn 7,142 (ms) | Spawn order kept after churn |
|---|---|---|---|---|
| bevy_ecs 0.20.1 via quasar-ecs | 2.1 | 24.7 with `get_mut`; 20.1 with `EntityOrder` + `iter_many_mut`; 63.8 entity-major via `run_in_order` | 4.1 (with `InOrder` hooks) | No natively; **yes through `EntityOrder`** |
| hecs 0.11.4 | 1.3 | 28.1; 5.1 with `view_mut` | 0.9 | No |
| shipyard 0.11.5 | 2.2 | 9.1 | 2.1 | No |
| flecs_ecs 0.2.2 | 0.7 | 79.5 | 5.0 | No |
| Plain `Vec` of records | 1.9 | 1.9 | 0.5 | Yes |

## MattMC-shaped tick: 5,000 mobs

Each mob's whole update runs before the next (entity-major), drawing from
its own Java-style 48-bit LCG, integrating velocity, checking a ground
plane and ageing. The list has been churned (1 in 7 replaced) first.

| Implementation | ns per mob | ms per tick | Share of a 50 ms tick |
|---|---|---|---|
| Plain `Vec<Rec>` (MattMC today) | 3.3 | 0.017 | 0.03% |
| `EntityOrder` + `iter_many_mut` query walk | 9.8 | 0.049 | 0.10% |
| `run_in_order` (full world access per entity) | 58.0 | 0.290 | 0.58% |

## Conclusion

The ordered pass costs far less than the 5% of a tick that would justify a
custom storage: about 0.07% of a 50 ms tick for the query walk and about
0.55% for the fully general `run_in_order`, on top of real per-entity work
that costs microseconds. Decision 1 stands: `bevy_ecs` behind `quasar-ecs`.

Guidance for games: walk `EntityOrder` with a query (`iter_many_mut`) when
an entity's update touches only its own components, and use
`run_in_order` when an entity's update must read or change other entities
or resources mid-walk (Minecraft-style ticks), where its cost is still
small.
