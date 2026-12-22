# quasar-voxel-world

Voxel backend for Quasar's world model.

* `policy`: section policies: how chunks store blocks (palette widths,
  word packing) and light (nibbles or bytes).
* `light`: configurable light: levels, colour channels, a sky from any
  direction or none, blocks that stop light on some sides, optional
  bounds and a reproducible update order, over `quasar-voxel`'s
  propagator.
* `grid_light`: light between grids. Ships and other moving grids get the
  light around them in each cell and give the world their lamps and shadows
  ([guide](../../docs/voxel-world.md#light-on-ships-and-other-moving-grids)).
* `generate`: a staged generation pipeline (status pyramid) that runs
  waves of tasks on the job pool with thread-count-independent results.
* `codec`: a chunk-column codec for `quasar-world` stores.
* `conformance`: a kit games run from their own tests to check their
  section policy and light rules against independent references.
* `structure`: named-block structures (prefabs) saved as JSON, which
  games stamp into their worlds, turned if they like, and the editor's
  voxel tools edit.
* `grids`: saves moving grids (ships, vehicles) all or nothing, finds them by
  scene and place, and shares them with other players:
  [Save and share moving grids](../../docs/moving-grids.md).
* `sculpt`: brushes that add, remove, paint and smooth blocks.
* `live` (feature): a whole block world that runs. `Voxels` loads blocks
  around viewers, lights them, makes their geometry in the background and
  records changes, which can be undone and saved as text. `BlockSet` reads
  the blocks from a file, and a `VoxelSetup` swaps any part for the game's
  own. With `VoxelsConfig::whole` it is a ship or another thing that is all
  there, and `split` returns what broke off. As a component: [Block worlds](../../docs/block-worlds.md).

## Using it

```toml
[dependencies]
quasar-voxel-world = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `voxel-world` feature (`quasar::voxel_world`).

Guide: [Voxel backend](../../docs/voxel-world.md). All crates: [docs/crates.md](../../docs/crates.md).
