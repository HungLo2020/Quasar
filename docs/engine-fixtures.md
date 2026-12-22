# Engine reference fixtures

Every engine-layer feature is proven inside Quasar on two reference
fixtures before MattMC or Black Ops adopts it (see `docs/engine-layer.md`).
They grow out of existing examples, so the examples' current tests keep
guarding the basics. Tracking issue: #69.

## Voxel fixture (MattMC-shaped): `examples/voxel-blocks`

It is a normal Quasar game: a plugin and a scene with a
[`VoxelWorld`](block-worlds.md), run by the engine's loop, loading and renderer.
What it models from MattMC:

* A 20 Hz server tick that runs in an `Ordered` schedule, with mobs as ECS
  entities ticked entity-major in insertion order (`run_in_order`), each
  with its own seeded RNG stream.
* 16x16x16 paletted sections with block and sky light (already there),
  then tickets and distance graphs, a generation status pyramid and a
  fixture chunk codec on `quasar-world` (Phase 2).
* Listen-mode singleplayer, a custom wire protocol and scripted bots
  (Phase 4).
* Retained terrain rendering and a shader-pack-style pass pipeline
  (Phase 3).

## Shooter fixture (Black Ops-shaped): `examples/nightwatch`

What it models from Black Ops:

* 20 Hz server frames that produce snapshots, consumed by a client.
* A 1,024-slot entity pool scanned in slot order, with `G_Spawn` slot
  reuse rules (`quasar_ecs::slots`).
* A small hosted script VM with threads, waits and notifies (Phase 5).
* A brush map with portals and thousands of props (Phases 2 and 3).
* 64 bots at 60 Hz over simulated latency (Phase 4).

## Gates

Each gate is an automated test. A game migrates the matching subsystem only
after its gate passes.

| Phase | Gate | Command |
|---|---|---|
| 1 | Pong and Starfall run on `quasar-runtime` with unchanged replays | `cargo test -p pong -p starfall` |
| 1 | Voxel fixture replays bit-identically across runs and 1, 2 and 4 worker threads | `cargo test -p voxel-blocks --test runtime_replay` |
| 2 | Voxel fixture's blocks pass the light conformance kit | `cargo test -p voxel-blocks --test conformance` |
| 2 | Shooter runs a 1,024-slot pool in slot order with snapshot hashes | `cargo test -p nightwatch --no-default-features --test slots` (and `--test map` for the brush map) |
| 3 | Voxel retained terrain, far terrain and shader-pack golden images (GPU culling and fallback identical); shooter draws 4,000+ props through portals, GPU and CPU culling identical, golden image, measured frame time | `cargo test -p voxel-blocks --test render -- --include-ignored` and `cargo test -p nightwatch --test props -- --include-ignored --nocapture` (both in `python3 tools/full_checks.py -s engine`) |
| 4 | Two players in one voxel world, building, over simulated latency and loss; shooter 64 bots over simulated latency | `cargo test -p voxel-blocks --test together` and `cargo test -p nightwatch --no-default-features --test net` (both in `python3 tools/full_checks.py -s engine`) |
| 5 | Everything above stays green with scripts and registries | `python3 tools/full_checks.py -s engine` |
| 6 | Fixture levels built by the editor and by CLI with the same commands | `cargo test -p quasar-editor` |
| 7 | Frame and memory budgets enforced | `python3 tools/full_checks.py -s engine-budgets` |

This table is updated as gates land; a command listed here must exist and
pass before its phase epic closes.
