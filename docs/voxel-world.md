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

A ship, a lift or a falling rock is a grid of its own. `light_grids` gives
each of its cells the light of the place where it is, however it is turned,
and gives the world the ship's lamps and shadows. Call it once a tick, after
things moved:

```rust
use quasar_voxel_world::grid_light::VolumeHost;

// One for each ship, kept between ticks.
let mut light = GridLight::new(LightConfig::default());

let mut host = VolumeHost::new(&mut world, &mut engine, &channels, &blocks);
light_grids(&mut host, GridPlace::default(), &mut [LitGrid {
    id: ship_id,
    light: &mut light,
    volume: &ship,
    block,
    props: &ship_blocks,
    place: GridPlace::new(transform, 2.5), // where it is, metres per cell
}]);
```

One grid is the *host* that the others are in: usually the streamed world.
What happens in a tick:

1. The blocks and lamps of the other grids count as if they were in the
   host's cells where they are now, and the host relights the cells where
   that changed. So ships shade and light the ground, and each other.
2. Each open cell of a ship takes the host's light at its middle. From there
   and from the ship's own lamps, light spreads through the ship's own cells.
   A closed cabin is dark until someone opens the door or puts in a lamp.

| To do this | Use |
| --- | --- |
| draw it | `light.take_changed()`, then `light.brick(chunk)` for [`VoxelRenderer::set_chunk_light`](voxel.md#light-without-new-geometry). No geometry is made again. |
| draw the world with it | `host.dirty` has the chunks with other light; make their geometry again, or give the renderer `engine.brick(...)` for them |
| light a character on deck | `light.light_at(point)`, and the world's light where that is `None` |
| take a ship out | `light.remove(id, &mut host)` before you forget it |
| light ships in empty space | `OpenSpace` as the host, with the light there. For lamps that reach from ship to ship, a `VolumeHost` with chunks around them. |
| use other rules | `LightProperties` for each grid, `LightConfig` for the levels |
| use a world with its own light | implement `LightHost` for it. The live [`Voxels`](block-worlds.md) has it, `Voxels::lit(id, light, place)` makes a `LitGrid` of one, and `show_light` hands the result to its `MeshReader`s (`take_light`). |
| shade with something that is no grid | `engine.covered.cover(id, cells)`, then `on_edit` with the cells it returns |

A grid that rests in steady light costs next to nothing. One that moves is
worked out again after a quarter of a cell (`GridLight::slack`), and when it
stops. The cost grows with the ship's blocks and lamps. With one core of a
cloud machine, for each tick, in a world of the same cell size
(`cargo run --release -p quasar-voxel-world --example grid_light_benchmark`):

| Hull | Blocks | Resting | Flying, 12 cells/s |
| --- | --- | --- | --- |
| 5x5x9 | 161 | under 0.001 ms | 0.7 ms |
| 12x8x24 | 985 | 0.001 ms | 2.4 ms |
| 32x16x48 | 5,260 | 0.004 ms | 11 ms |

200 small hulls at rest take 0.13 ms together. For very large ships in
flight, set `slack` to 1 or more, or call `light_grids` every few ticks.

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

Grids that move have a store, an index and messages of their own in `grids`:
[Save and share moving grids](moving-grids.md).

## Conformance kit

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
