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

Grids that move have a store, an index and messages of their own in `grids`:
[Save and share moving grids](moving-grids.md).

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
