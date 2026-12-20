# Voxel Blocks

A small block world built on Quasar's voxel stack with MattMC-style defaults:
16³ chunks in 80-block columns, per-block models through the culled-model
extractor, AO, block and sky light, and cutout and translucent layers. Block
textures are procedural and the game is original. Edits stay in memory.

```sh
cargo run --release -p voxel-blocks
cargo run --release -p voxel-blocks -- --headless --autoplay --ticks 600 --screenshot /tmp/blocks.png
cargo run --release -p voxel-blocks -- --headless --ticks 1 --radius 32 --screenshot /tmp/far.png --benchmark-file /tmp/blocks.json
cargo run --release -p voxel-blocks -- --benchmark --benchmark-frames 240 --benchmark-file /tmp/blocks-frames.json
cargo run --release -p voxel-blocks -- --headless --tall --travel --radius 32 --ticks 1200
cargo run --release -p voxel-blocks -- --showcase --night
cargo run --release -p voxel-blocks -- --headless --showcase --night --ticks 400 --screenshot /tmp/garden.png
```

## Controls

| Input | Action |
|---|---|
| `W/A/S/D`, mouse | Walk, look |
| `Space` | Jump (fly up while flying) |
| `Left Shift` | Fly down |
| `F` | Toggle flying |
| `N` | Toggle night |
| Left mouse | Break the outlined block |
| Right mouse | Place the selected block |
| `1`-`9`, wheel | Select a hotbar block |
| `F11` / `Escape` | Fullscreen / quit |

Blocks: stone, dirt, grass, planks, a half slab (custom model with shaped
faces), glass (translucent, sorted), leaves (cutout), a lamp (light level
14) and logs. The showcase adds water, red, green and blue lamps, rose
glass, grass tufts and flowers.

## Showcase

`--showcase` turns on the optional voxel features, so they can be seen
together (it is off by default, and the stress budgets never use it):

- **Coloured light.** Block light is three nibble channels (red, green,
  blue), each flooded by its own `PropagationRules`. Blocks give a colour
  with `light = [r, g, b]` and hold channels back with
  `filter = [r, g, b]` in `blocks.toml`: a white lamp behind rose glass
  shines pink, and water dims red most.
- **A custom vertex format.** Meshing uses `VertexShade { fine: true }` and
  `CulledInput::colour_light`, and `showcase::vertex_format()` (24 words per
  quad) carries the per-corner red, green, blue and sky light to the GPU.
  Where block light outshines the sky the vertex takes the light's colour.
- **Water.** A `water` block (`form = "fluid"`) and a `level` channel.
  `FluidExtractor` meshes it: flat pools, tops sloped towards thin edges
  with the flowing texture turned downhill, and falls. Seas fill the low
  ground; placed water is a source that falls and spreads up to seven
  cells every five ticks, and drains when its source is removed. You swim
  up with `Space`.
- **Plant variants.** Grass tufts and flowers (`form = "plant"`) pick a
  weighted random model and offset per position with `VariantModels`, so
  they keep their look when a chunk is remeshed.
- **Biomes.** A coarse `biome` channel (`shift` 2: one value per 4x4x4
  cells) holds meadow, dry steppe or frost. It decides which plants grow,
  and a position-aware model source tints grass tops and tufts with it. The
  HUD shows the biome you look at.
- **Layered far terrain** (`--far 3 --far-layered` unless `--far` is
  given), with seas.
- **The editor's sculpt brush.** A rock arch over the garden
  (`assets/structures/arch.structure.json`) is made only by `voxel.sculpt`
  strokes in the editor, from `tests/editor/arch.actions`: sphere strokes
  add stone along a curve, a smooth stroke rounds it, paint strokes put
  grass on top and crystal ore down a leg, and a remove stroke cuts a
  window. `tests/editor.rs` checks the committed file matches the script
  (`QUASAR_BLESS=1` rewrites it); the hut beside it is made the same way
  with the place and fill tools.

Once the spawn area loads, a garden is built in front of you: a sand
terrace with red, green and blue lamps on posts, a white lamp in rose
glass, and a spring on a pillar whose water falls and spreads over the
terrace, under the sculpted arch. You hover in front of it, flying. Add `--night` (or press `N`) to see the
light colours. `tests/showcase.rs` checks the light channels against a full
recompute, the flow, draining and the vertex format, and the
`showcase_night` golden image checks the garden's colours.

## What it uses

- `quasar-voxel`: a five-channel `Schema` (paletted blocks and orientation,
  sparse multi-cell parts, nibble block and sky light). It also provides a
  deterministic `VoxelSource`, `BlockCatalog` placement and removal through
  `EditBatch`, DDA raycasts, and `Propagator` light with game
  `PropagationRules`. Sky light falls without loss, leaves dim it, and lamps
  emit. Edits relight incrementally with `Propagator::update`.
- `quasar-voxel-view`: a `StreamingPlanner` loads whole columns around the
  player (4 per tick, ahead of the view first). In the window their chunks
  generate in the background (`quasar_voxel::GenerationQueue`), and
  finished columns are lit within 3 ms per tick (`world::LOAD_BUDGET`). Per-chunk `Connectivity`
  masks feed a `VisibilityGraph` traversal, which skips chunks hidden behind
  terrain ("cave culling") through `VoxelRenderer::set_visible_chunks`.
- `quasar-voxel-mesh`: `CulledModelExtractor` jobs on a `quasar-jobs` pool,
  tracked by a `RemeshQueue` so stale results are dropped.
- `quasar-render-voxel`: packed quads and model vertices in paged arenas, GPU
  culling with multi-draw indirect, fog, an outline overlay and a 2D HUD.

Newly loaded columns fill their all-air chunks with sky light uniformly and
seed only the cells whose light can still raise a neighbour: the bottom of
the open sky, and the side cells facing a loaded neighbour that is darker.
Loaded neighbours then flood in only where they would raise the new column.
Tests check the result against a full recompute, also after flying through
a tall world with background streaming.

## A MattMC-sized world (stress)

`--tall` makes the world 384 blocks (24 chunks) tall like Minecraft 1.18+:
deep stone with caves and ore under hills around y 64-105, and mountains up
to about y 200. `--travel` flies straight ahead so terrain streams in every
tick (headless runs then mesh in the background like the window). At
radius 32 that is about 88,000 chunks and 33 million quads.
`tests/editor_stress.rs` (ignored; run with `--release -- --ignored`) opens
a full-height 48 x 384 x 48 region of it in the editor's voxel tool. Results
and fixes: [docs/measurements/voxel-stress.md](../../docs/measurements/voxel-stress.md).
A dedicated server (`--server`) sets `BlockWorld::meshing = false`.

## Headless and benchmarks

`--headless` runs fixed ticks without a window. Meshing waits for its jobs
each tick, so results are deterministic regardless of thread count. The run
prints counts, a world hash, the settle time (generate, light and mesh the
view radius), tick timings, and where main-thread time went during the
settle and the ticks (`settle_*_ms`, `ticks_*_ms`). `--screenshot` renders offscreen (meshes
upload as they finish, so they never pile up on the CPU) and reports the
voxel renderer's CPU prepare time and GPU geometry size. `--benchmark-file` writes the same
numbers as JSON. Every headless run ends by timing cave culling
(`visible_chunks`) from the player in eight directions: `cull_median_ms` is
the median call, `cull_visible` the mean visible chunks, and `cull_hash` a
hash of the visit orders (equal hashes mean identical culling).
`--no-occlusion` disables connectivity culling for comparison.

## Server, networking, packs and pipelines

The same world runs as a 20 Hz server with mobs and an ordered tick
(`--server`), and over `quasar-replicate` with this game's own wire format
(`VoxelCodec`):

```sh
cargo run --release -p voxel-blocks -- --server --autoplay --ticks 200      # headless server tick
cargo run --release -p voxel-blocks -- --listen --ticks 100 --radius 2      # singleplayer: server + player in one process
cargo run --release -p voxel-blocks -- --serve 127.0.0.1:25600 --clients 2  # dedicated TCP server
cargo run --release -p voxel-blocks -- --connect 127.0.0.1:25600 --name player
cargo run --release -p voxel-blocks -- --connect 127.0.0.1:25600 --name bot1
```

The server steps a tick only when every client's command for it has
arrived, so a run gives the same results over TCP, UDP or the in-memory
link. `--pack DIR` layers a data pack over the base blocks (repeatable; see
`tests/packs/`), `--far N` adds far-terrain LOD levels beyond the view
radius (`--far-layered` builds them from layered columns, so tree crowns
overhang the ground), `--pipeline FILE` draws through a shader-pack pipeline (for example
`assets/pipelines/dusk/pipeline.json`, see the
[frame composer](../../docs/render-graph.md)) and `--sculpted` adds
bevelled stone and valley mist. `--help` lists every option.

## Stress testing and budgets

Voxel Blocks is Quasar's voxel stress test. [`budgets.json`](budgets.json)
sets time and memory budgets for headless runs (settle time, tick mean and
p99, heap and RSS peaks, worker-count independence, and cave culling in a
radius-32 tall world), checked by
`python3 tools/check_budgets.py --only voxel-blocks` and by
`tools/full_checks.py` before every release.
