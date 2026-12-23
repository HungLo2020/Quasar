# Voxel Blocks

A small block game, put together the way a large one on Quasar would be: a scene
file with a `VoxelWorld`, the engine's loading, light and drawing, and code only
for what is special about this game. The guide walks through it:
[Block worlds](../../docs/block-worlds.md#putting-a-large-game-together).

It is also Quasar's voxel stress test ([below](#stress-testing-and-budgets)).

```sh
cargo run --release -p voxel-blocks
cargo run --release -p voxel-blocks -- --showcase --night
cargo run --release -p voxel-blocks -- --headless --autoplay --ticks 600 --screenshot /tmp/blocks.png
```

Blocks, their pictures and the creatures are files in `assets/content/base`.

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
| `F11` / `Escape` | Fullscreen / pause menu |

Blocks: stone, dirt, grass, planks, a half slab (custom model with shaped
faces), glass (translucent, sorted), leaves (cutout), a lamp (light level
14) and logs. The showcase adds water, red, green and blue lamps, rose
glass, grass tufts and flowers.

## Menu, worlds and the Deep

- **The menu** makes a world from a name, a seed (words work too) and with or
  without mountains, and lists the saved ones with a picture, the date and the
  time played. Copy one, delete one, or go on where you were.
- **`Escape` pauses.** Nothing moves until you go on. "Save and leave" goes back
  to the menu. A world is also saved every five minutes and when the window
  closes; the last few saves are kept.
- **Creatures** wander about: sheep, curious cats, shy hares, and crawlers in the Deep. Each
  kind is a file in `assets/content/base/data/kinds`, and a change to it shows at once in the
  running game. Each is saved with the ground it stands on and
  sleeps while that is unloaded, so a large world costs no more than what is
  near.
- **The purple gate** behind the starting point leads to the Deep, a cavern under
  a ceiling of rock, with glowing ore, blocks and creatures of its own. It stands
  still while nobody is there. Creatures walk through the gate as well.

- **Friends.** Press `Escape` and "Let friends join"; it shows the address that
  they type into their menu. All build in the same world, each in the dimension
  they like, and the host's computer saves it. Who comes back under the same name is
  where they were.

The screens are scene files (`scenes/menu.scene.json`, `loading`, `paused`,
`leaving` and `hud`), and `src/menu.rs` says what their buttons do. A game is
always in one of the states `Menu`, `Loading`, `Playing`, `Paused` or `Leaving`;
the systems that play it run in `Playing` and check nothing else.
`src/creatures.rs` has the gates, and what creatures can do in eight small
[behaviours](../../docs/behaviours.md). The Deep is a `Level` in
`scenes/main.scene.json`.

Whoever names a world, a scene or something to watch (`--world`, `--scene`,
`--autoplay`, `--travel`, `--benchmark`, `--remote`) gets there without the menu.
`--world NAME` plays a saved world, or makes it, also with `--headless`:

```sh
cargo run --release -p voxel-blocks -- --headless --world test --saves /tmp/worlds --creatures 4 --ticks 600
```

A save is a folder of readable JSON files. `--saves DIR` puts them elsewhere than
in the game's save folder, and `--creatures N` sets how many live on every 64 x 64
blocks.

## Build in its world

```sh
cargo run --release -p voxel-blocks-editor
```

opens `scenes/main.scene.json` in the [editor](../../docs/editor.md), with this
game's terrain and renderer. Press **Edit its blocks** on the node `world`, or run
the action `voxel.open`; Play tries it out. `editor/tests/world.rs` builds
something and finds it again in the game that runs without the editor.
`--scene FILE` plays another scene, and `--remote ADDR` lets scripts, an AI agent
or the editor watch and control the game in the window.

## Showcase

`--showcase` turns on the optional voxel features, so they can be seen
together (it is off by default, and the stress budgets never use it):

- **Coloured light.** Block light is three nibble channels (red, green,
  blue), each flooded by its own `PropagationRules`. Blocks give a colour
  with `light = [r, g, b]` and hold channels back with
  `dims = [r, g, b]` in `blocks.toml`: a white lamp behind rose glass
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

## Where things are

- [src/game.rs](src/game.rs): the game's plugin and its systems. `VoxelPlugin`
  loads, lights and meshes the world around the player, and
  `StandardRenderPlugin` draws it.
- [src/world.rs](src/world.rs): the rules, the player and the water.
- [src/terrain.rs](src/terrain.rs): the ground of both levels.
- [src/creatures.rs](src/creatures.rs): the gates and what creatures can do.
- [src/menu.rs](src/menu.rs): what the buttons do.
- [src/showcase.rs](src/showcase.rs): channels, light and geometry of its own.

## A tall world (stress)

`--tall` makes the world 384 blocks (24 chunks) tall:
deep stone with caves and ore under hills around y 64-105, and mountains up
to about y 200. `--travel` flies straight ahead so terrain streams in every
tick (headless runs then mesh in the background like the window). At
radius 32 that is about 88,000 chunks and 33 million quads.
`tests/editor_stress.rs` (ignored; run with `--release -- --ignored`) opens
a full-height 48 x 384 x 48 region of it in the editor's voxel tool, and
edits the whole world in place.
A server never makes geometry, because nothing draws it.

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

`--host PORT` lets others join, and `--join ADDR` joins, with `--name` as what
others see. With `--headless` a host is a server where nobody plays, and one who joins
is moved by `--autoplay`. `--server` is something else: a 20 Hz tick with mice that move and breed
(`data/kinds/mouse.json`) in a fixed order, to check that every run gives the same results.

```sh
cargo run --release -p voxel-blocks -- --host 7600                                  # play, and let others join
cargo run --release -p voxel-blocks -- --join 127.0.0.1:7600 --name Ann
cargo run --release -p voxel-blocks -- --headless --host 7600 --ticks 100000        # only a server
cargo run --release -p voxel-blocks -- --headless --join 127.0.0.1:7600 --autoplay
cargo run --release -p voxel-blocks -- --server --autoplay --ticks 200
```

[Playing together](../../docs/multiplayer.md) explains how it is made.
`--pack DIR` puts a pack on top of the game's own blocks and creatures (repeatable;
`tests/packs/foxes` adds a fox and its den without any code, see
[Content in files](../../docs/content.md)), `--far N` adds far-terrain LOD levels beyond the view
radius (`--far-layered` builds them from layered columns, so tree crowns
overhang the ground), `--pipeline FILE` draws through a shader-pack pipeline (for example
`assets/pipelines/dusk/pipeline.json`, see the
[frame composer](../../docs/render-graph.md)) and `--sculpted` adds
bevelled stone and valley mist. `--help` lists every option.

## Stress testing and budgets

Voxel Blocks is Quasar's voxel stress test. [`budgets.json`](budgets.json)
sets time and memory budgets for headless runs (settle time, tick mean, p99 and
longest, heap and RSS peaks, worker-count independence, and cave culling in a
radius-32 tall world). One of them flies over about a thousand creatures, which
fall asleep and wake up as the land goes by, while the world is saved every four
seconds: no tick may take longer than 40 ms, and in the end every creature has
to be in the save exactly once. They are checked by
`python3 tools/check_budgets.py --only voxel-blocks` and by
`tools/full_checks.py` before every release.
