# Voxel backend (`quasar-voxel-world`)

The voxel backend joins `quasar-voxel` (storage, propagation) to
`quasar-world` (cells, streaming, persistence). Every rule is the game's: the
crate ships general mechanisms and no presets for any one game. Umbrella
feature: `voxel-world`.

Its module `live` (feature `live`) is a whole block world that runs: blocks
from a file, loading around viewers, light, geometry, edits with undo, and
what was built as a readable file. Games use it as a component:
[Block worlds](block-worlds.md). The rest of this page is about the parts
underneath.

## Section policies

`SectionPolicy` decides how chunks store blocks and light: the block
palette (`ThresholdPalette`: smallest width, widest palette, direct-id width,
spanning or non-spanning word packing), the light channels (from its
`LightConfig`) and whether light is nibbles (levels up to 15) or a byte per
cell. `policy.schema()` creates the block channel, one block-light channel
per colour and a sky-light channel when the config has a sky; games add
their own channels to the returned schema.

```rust
use quasar_voxel::{BitPacking, PaletteGrowth, ThresholdPalette};
use quasar_voxel_world::{LightConfig, SectionPolicy};

let policy = SectionPolicy {
    light: LightConfig { block_channels: 3, ..LightConfig::default() }, // RGB
    nibble_light: true,
    ..SectionPolicy::new("my-game", ThresholdPalette {
        min_bits: 4,
        max_indexed_bits: 8,
        direct_bits: 15,
        packing: BitPacking::NonSpanning,
        growth: PaletteGrowth::KeepOrder,
    })
};
let (schema, channels) = policy.schema();
```

## Light

`LightEngine` runs light over `quasar-voxel`'s propagator with the game's
`LightConfig` and `LightProperties`:

| Setting | What it does |
| --- | --- |
| `max_level` | Brightest level (15 fits nibbles; up to 255). |
| `step` | Smallest cost of entering a cell. A cell costs `max(step, opacity)`; an opacity at or above `max_level` stops light. |
| `block_channels` | 1 for white light, 3 for RGB (or any number). Blocks emit and filter each channel separately, so red glass passes red and stops blue. |
| `sky` | `None` (caves, space, underworlds) or a `Sky` with `up`, the side the sky is on (`Up::Y` for a sky above, `Sky::on(face)` for a sun on one side, `Up::Radial { center }` for a planet lit from every side, each cell's sky on its own up side), and `keeps_full_strength` (full sky light moving down through clear cells loses nothing, so open shafts stay fully lit). |
| `bounds` | `None` for an unbounded world, `Bounds::height(min_y, max_y)` for a fixed height, or any box. |
| `order` | The queue discipline, so the update order is reproducible and can match a reference. |

`LightProperties` describes blocks: `opacity(block, kind)` per light kind
(each block channel and the sky), `emission(block, channel)`, and
`blocks_face(block, face)` for blocks that stop light on some sides only
(a slab's bottom, one side of a half wall; return `true` from
`has_face_blocking` to turn the per-face checks on).

Sky light enters at the bounds and wherever the cell above (on the sky's
side, per cell for a radial sky) is in an unloaded chunk, so worlds need no fixed height. When a
chunk loads on the sky side of a lit chunk, `light_chunks` takes back the
sky light that came in through the gap. `light_chunks` floods newly loaded
chunks from emitters, the sky and light already in loaded neighbors;
`on_edit` relights after block changes. `LightRules` (the per-channel
`PropagationRules`) is public for games that drive a `Propagator` directly.

### Light on ships and other moving grids

In a game with the [`VoxelWorld`](block-worlds.md#ships-and-other-things-made-of-blocks)
component this works by itself. What follows is for games that use the crates
directly.

A ship, a lift or a falling rock is a grid of its own. Its `GridLight` holds
three things for each of its cells: the light of its own lamps, how much sky
light its blocks leave, and how far light from outside gets in. None of that
depends on where the grid is, so a ship that flies needs no new light:

```rust
use quasar_voxel_world::{GridLight, LightConfig};

// One for each ship, kept between ticks.
let mut light = GridLight::new(LightConfig::default());

// Each tick. Quick unless its blocks changed or it tipped onto another side.
light.update(&ship, block, &ship_blocks, transform.rotation.inverse() * up);
```

The renderer puts the light of all grids together where they are. Shade adds
up. A lamp of another grid counts as far as light from outside gets in, so a
closed cabin stays dark until someone opens the door.

| To do this | Use |
| --- | --- |
| draw it | `light.take_changed()`, then `light.brick(chunk)` for [`VoxelRenderer::set_chunk_light`](voxel.md#light-without-new-geometry), and [`set_light_reaches`](voxel.md#light-from-one-grid-on-another) each frame |
| light a ship by the world | give the renderer `engine.brick(...)` for the world's chunks around it; `NearLight` tells which are due |
| light a character | `light.at(point)` for each ship and `LightAt::baked` for the world, put together with `LightAt::with` |
| light a large ship on another thread | `read` looks at the blocks, `spread` does the rest and doesn't need them |
| use other rules | `LightProperties` for each grid, `LightConfig` for the levels |
| use the live [`Voxels`](block-worlds.md) | `read_light`, `show_light` and `show_near_light`, which hand it to its `MeshReader`s (`take_light`) |

Two things to know: the world's own light, as in `LightEngine::level`, doesn't
have the ships in it, and a ship's lamp shines through thin walls of *other*
grids. Sky light and a grid's own lamps never go through walls.

The light is kept for the whole box around a grid, also where it is empty. A
grid whose box has more than 16,384 chunks (400 cells along each side, say) has
no light and no shade; `GridLight::is_too_large` tells.

What it costs, on one core of a cloud machine, for five hollow ships of
200x50x50 cells (80,838 blocks each) that fly at 50 cells a second and turn
(`cargo run --release -p quasar-voxel-world --example grid_light_benchmark`):

| | Time |
| --- | --- |
| all five, each tick, with 8 chunks of the world's light around them | 1 ms |
| a new ship, once | 200 ms, on another thread |
| a ship that tips onto another side | 80 ms, on another thread |
| one block placed or taken | 0.1 ms |

`examples/voxel-drift --walk` has a lander that hovers over a planet with a
lamp in its floor.

## Generation pipeline

`Pipeline` is a status pyramid: stage `s` on a cell needs every cell within
the stage's radius to have finished `s` stages, and requests widen
automatically. `run_wave` runs every ready task (in stage, then cell order)
on a `JobPool` scope; tasks read a snapshot and return their own cell's
data, and results are applied in task order, so output is the same with 0,
1 or N workers. Cross-cell features are written by pulling (each cell places
the parts of nearby features inside it). The game lists its own stages and
radii.

## Codecs

`ColumnCodec<L>` implements `quasar_world::CellCodec` for a column of
sections (with or without derived light). It is the crate's own format;
games with an existing save format write their own `CellCodec`.

## Conformance kit

It is in `quasar-test`, with the feature `voxel`: `quasar_test::conformance`.

`conformance::sections::<L>(policy)` checks that chunks store what the
policy says: bits per entry at every palette threshold, words per chunk,
first-use palette order, the word packing and the nibble layout, both for
chunks grown one write at a time and for compacted ones.
`conformance::light(policy, props, ids)` builds a 3x3x2-chunk world with
blocks in six roles (air, opaque, clear, filter, emitter, opaque emitter),
lights it in two batches, applies placements and removals, and after each
step compares every loaded cell of every light channel with an independent
reference implementation of the same config and properties, plus spot values
derived from the config (an emitter's falloff, overhangs, canopies, light
around a wall). Games run both from their own tests with their own block
registry; `examples/voxel-blocks/tests/conformance.rs` is the fixture's.
