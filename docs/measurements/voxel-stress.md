# Voxel stress: a MattMC-sized world (2026-12-20)

The `voxel-blocks` example scaled to the size of MattMC's worlds, to find
where the voxel stack and the editor stop keeping up. Everything here was
measured on a 4-core cloud machine with no GPU (Vulkan through lavapipe on
the CPU), release builds. GPU frame times on that machine are meaningless,
so this page reports CPU work only.

## The stress world

- `--tall`: a 384-block (24-chunk) world like Minecraft 1.18+, with a deep
  stone layer, caves and ore under hills around y 64-105, and mountains up
  to about y 200 (`terrain::Shape::tall`). The default world stays 80 blocks
  tall and keeps its hashes.
- `--travel`: the player flies straight ahead 20-40 blocks above the ground
  at flying speed, so new columns stream in every tick. Headless runs then
  mesh in the background as the window does (no waiting per tick).
- Headless runs print where main-thread time went (`stages settle_*` and
  `ticks_*`: generation, light, mesh preparation, mesh waits, unloads) and
  `volume_mb`. Screenshots add `geometry_mb` (GPU geometry) and
  `prepare_us`.

```sh
cargo run --release -p voxel-blocks -- --headless --tall --travel --radius 32 --ticks 1200
cargo run --release -p voxel-blocks -- --headless --tall --radius 32 --ticks 1 --screenshot /tmp/tall.png
cargo test --release -p voxel-blocks --test editor_stress -- --ignored --nocapture
```

At radius 32 the tall world holds about 3,700 columns, 88,000 chunks and
33 million quads (340 MB of GPU geometry).

## What was wrong, and the fix

| Problem | Before | After | Fix |
|---|---|---|---|
| Heap at radius 32 (tall) | 5,469 MB | 73-107 MB | Headless runs and the desktop benchmark settled the whole view before anything took the meshes, so every CPU-side quad (about 120 bytes each) piled up. `BlockWorld::settle_with` hands meshes to the renderer (or drops them) as they finish. |
| Initial load, radius 32 (tall) | 28.1 s | 14.4 s | Light: a new column seeded every side cell of its open sky and every lit cell of its neighbours' facing walls, re-flooding sky that was already 15. Seeds now go in only where the cell across the face would actually rise. Same light, checked against a full recompute. Light time per column fell 3.4x. |
| Worst tick while flying, radius 32 (tall) | 22.4 ms (p99) | 7.3 ms (p99) | Three causes: generation blocked the tick (`quasar_voxel::GenerationQueue` now builds chunks on the job pool and the game lights finished columns within a 3 ms budget); every unload sorted all 88,000 chunk coordinates (`Volume::evict_generated` no longer sorts, and `evict_generated_at` drops just the chunks that left); mesh scheduling did five set lookups per waiting chunk every tick (now once per column). |
| Connectivity masks | per-cell palette decode | one storage pass | `chunk_connectivity` reads the chunk with `Storage::for_each`. |
| Dedicated server heap | 166 MB | 3.6 MB | The server meshed every chunk and kept the geometry it never draws. `BlockWorld::meshing = false` skips it. |

Mean tick while flying at radius 32 went from 4.5 ms to 2.6 ms; at radius
16 the p99 is about 6-7 ms.

## Editor

`tests/editor_stress.rs` cuts a full-height 48 x 384 x 48 region (nine
chunk columns, 148,837 blocks, a 2.9 MB `.structure.json`) out of the tall
world and opens it with the editor's voxel tool.

| | Before | After |
|---|---|---|
| Blocks drawn | 4,000 of 44,780 visible | all 44,780 |
| `voxel.place` (one block), p99 | 13.0 ms | 0.03 ms |
| `undo`, p99 | 12.7 ms | 0.03 ms |
| Tool paint right after an edit, p99 | (capped) | 1.3 ms |
| 16 x 16 x 16 fill | 13.9 ms | 13 ms |
| Open (parse + surface) | 50 ms | 160 ms |

The tool drew only the first 4,000 surface blocks, because the GPU pass
takes 4,096 boxes. It now draws them instanced, 4,096 to a pass, with as
many passes as needed. Each edit used to copy the whole structure first,
and the surface was found again from scratch on every paint. Edits now
apply in place (a refused cell rolls back), and the surface set is kept up
to date by each edit. Workbench frames stay under 0.1 ms.

## Still open

- **Cave-culling walk:** 2.4 ms of the 3.3 ms per-frame render preparation
  at radius 32 walks 10,500 visible chunks through hash maps
  (`VisibilityGraph::traverse`). The time is mostly cache misses on an
  88,000-entry map. A dense grid around the camera would cut it. Minecraft
  pays a similar cost, so it is not a blocker.
- **Generation:** about 1.3 ms of CPU per chunk column for the example's
  terrain. It runs on the job pool, so it no longer stalls frames.
- **GPU time** wasn't measured (the machine has no GPU). The windowed run
  under lavapipe spent 2.3 ms of CPU per frame preparing a radius-16 tall
  world.

## Budgets

`examples/voxel-blocks/budgets.json` has a `tall world radius 16, flying`
run (settle, mean and p99 tick, heap, RSS). `tools/full_checks.py` runs it
and the editor stress test, so every release checks them. The dedicated
server and radius-8 heap budgets were tightened to 32 MB.
