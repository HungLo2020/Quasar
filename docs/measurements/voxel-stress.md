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
| Heap at radius 32 (tall) | 5,469 MB | 73-107 MB | Headless runs and the desktop benchmark settled the whole view before anything took the meshes, so every CPU-side quad (about 120 bytes each) piled up. `BlockWorld::settle_with` (now `Voxels::settle_with`) hands meshes to the renderer (or drops them) as they finish. |
| Initial load, radius 32 (tall) | 28.1 s | 14.4 s | Light: a new column seeded every side cell of its open sky and every lit cell of its neighbours' facing walls, re-flooding sky that was already 15. Seeds now go in only where the cell across the face would actually rise. Same light, checked against a full recompute. Light time per column fell 3.4x. |
| Worst tick while flying, radius 32 (tall) | 22.4 ms (p99) | 7.3 ms (p99) | Three causes: generation blocked the tick (`quasar_voxel::GenerationQueue` now builds chunks on the job pool and the game lights finished columns within a 3 ms budget); every unload sorted all 88,000 chunk coordinates (`Volume::evict_generated` no longer sorts, and `evict_generated_at` drops just the chunks that left); mesh scheduling did five set lookups per waiting chunk every tick (now once per column). |
| Connectivity masks | per-cell palette decode | one storage pass | `chunk_connectivity` reads the chunk with `Storage::for_each`. |
| Dedicated server heap | 166 MB | 3.6 MB | The server meshed every chunk and kept the geometry it never draws. `BlockWorld::meshing = false` skips it. |

Later, `Voxels` got a limit on how much geometry waits to be made, which
took the heap of `tall world radius 16, flying` to 69 MB.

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

### The whole world in place

The editor also edits block worlds where they are, with the
game's own terrain and light. The same test does that in the tall world
(2026-12-22, release build):

| | |
|---|---|
| Open the world | 2 ms |
| `voxel.place`, `undo`, p99 | 0.04 ms |
| `voxel.sculpt`, radius 5, p99 | 0.4 ms (undo 0.1 ms) |
| Empty a 4 x 4 shaft from bottom to top | 3.3 ms (undo 0.3 ms) |
| Save | 19 ms |

It fails when one block takes 5 ms, a brush stroke longer than a frame at
60 Hz, or the shaft 100 ms, also in a debug build.

## Cave culling

The cave-culling walk (`VisibilityGraph::traverse`) was the largest CPU
cost left per frame: it visited about 11,000 chunks through two hash maps
(an 88,000-entry mask map and a visited set). The masks now live in a dense
grid that wraps around the loaded region, each slot holding the chunk's
mask and a per-traversal mark, so neighbours are read from nearby memory.
The traversal also reuses its buffers and asks the frustum about each chunk
once, and the frustum test runs its six planes without building boxes.

```sh
cargo run --release -p voxel-blocks -- --headless --tall --radius 32 --ticks 1
```

| Radius 32, tall world, 8 view directions | Before | After |
|---|---|---|
| `cull_median_ms` (one traversal) | 0.9-1.3 ms | 0.51 ms |
| Visible chunks per traversal | 11,432 | 11,432 |
| `cull_hash` (visit orders) | `a291b8d8898165b9` | `a291b8d8898165b9` |

The same hash means the same chunks in the same order. A randomized test
(`dense_grid_traversal_matches_the_reference`) also compares the new walk
with the old one through streaming, teleports and slot collisions. The
`tall world radius 32, cave culling` budget run fails above 1 ms.

## Still open

- **Generation:** about 1.3 ms of CPU per chunk column for the example's
  terrain. It runs on the job pool, so it no longer stalls frames.
- **GPU time** wasn't measured (the machine has no GPU). The windowed run
  under lavapipe spent 2.3 ms of CPU per frame preparing a radius-16 tall
  world.

## Budgets

`examples/voxel-blocks/budgets.json` has a `tall world radius 16, flying`
run (settle, mean and p99 tick, heap, RSS) and a `tall world radius 32,
cave culling` run (`cull_median_ms`, settle, heap, RSS). `tools/full_checks.py` runs it
and the editor stress test, so every release checks them. The dedicated
server and radius-8 heap budgets were tightened to 32 MB.
