# Voxel backend (`quasar-voxel-world`)

The voxel backend joins `quasar-voxel` (storage, propagation) to
`quasar-world` (cells, streaming, persistence) with policies that can
reproduce Minecraft's chunk behaviour. Umbrella feature: `voxel-world`.

## Section policies

`SectionPolicy` decides how 16x16x16 sections (`Cube16`, cells in `x`, `z`,
`y` order) store blocks and light. `SectionPolicy::minecraft(states)`:

| Distinct states | Bits per entry | Storage |
| --- | --- | --- |
| 1 | 0 | single value |
| 2 to 16 | 4 | palette, first-use order |
| 17 to 256 | 5 to 8 | palette |
| more | `ceil(log2(states))` | global ids |

Entries never span 64-bit words; light is 2,048-byte nibble arrays with the
even index in the low nibble. `policy.schema()` creates the block,
block-light and sky-light channels.

## Light

`LightEngine` runs block and sky light over `quasar-voxel`'s propagator
(highest level first, FIFO within a level, six face neighbors):

* entering a cell costs `max(1, light_block)`; 15 stops light;
* sky light falling straight down from 15 into a cell with `light_block 0`
  stays 15, so open shafts are fully lit while light under a leaf canopy
  keeps dropping one level per cell;
* the top cell of each column receives sky from above the world.

`light_chunks` floods newly loaded chunks from emitters, the sky and light
already in loaded neighbors; `on_edit` relights after block changes.
`PropagationRules::cost_from` (new in `quasar-voxel`) lets rules depend on
the level being spread, which the sky rule needs.

## Generation pipeline

`Pipeline` is a status pyramid: stage `s` on a cell needs every cell within
the stage's radius to have finished `s` stages, and requests widen
automatically. `run_wave` runs every ready task (in stage, then cell order)
on a `JobPool` scope; tasks read a snapshot and return their own cell's
data, and results are applied in task order, so output is the same with 0,
1 or N workers. Cross-cell features are written by pulling (each cell places
the parts of nearby features inside it). `minecraft_stages()` gives a
Minecraft-shaped stage list; a port supplies its version's exact list.

## Codecs

`ColumnCodec<L>` implements `quasar_world::CellCodec` for a column of
sections (with or without derived light). It is the fixture's own format;
Minecraft's region and NBT formats stay in the port.

## Conformance kit

`conformance::sections(policy, states)` checks palette thresholds, words
per section, first-use order, packing, cell index and nibble layout, both
for sections grown one write at a time and for compacted ones.
`conformance::light(policy, props, ids)` builds a 3x3-column world, lights
it in two batches, applies placements and removals, and after each step
compares every loaded cell with an independent reference implementation of
the rules, plus in-game spot values (torch falloff, overhangs, canopies,
light around a wall). A port runs both from its own tests with its block
registry; `examples/voxel-blocks/tests/conformance.rs` is the fixture's.
