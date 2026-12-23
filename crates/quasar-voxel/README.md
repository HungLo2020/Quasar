# quasar-voxel

Voxel storage and rules for [Quasar](../../README.md): chunks with typed channels,
block definitions, edits, raycasts, collision queries, light propagation, liquids and
grids that move and break apart. It has no rendering.

```rust
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{Cube16, EditBatch, EditOptions, Schema, StorageKind, TieBreak, Volume};

let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, 0u16);
let mut world = Volume::<Cube16>::new(schema);

let mut batch = EditBatch::new();
batch.set(block, IVec3::new(4, 0, 0), 1);
let result = world.apply(&batch, EditOptions::default());
assert_eq!(result.changed, 1);

let eye = Vec3::splat(0.5);
let hit = world.raycast(block, eye, Vec3::X, 16.0, TieBreak::default(), |_, b| b != 0);
assert_eq!(hit.unwrap().voxel, IVec3::new(4, 0, 0));
```

```toml
quasar-voxel = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | |
|---|---|
| `jobs` | Generate chunks on worker threads |
| `liquid` | Water and lava that flow, with `quasar-liquid` |
| `serde` | `Serialize` and `Deserialize` for block definitions and edits |

For a block world in a game, start with the `VoxelWorld` component
([block worlds](../../docs/block-worlds.md)).

Guide: [Voxel library](../../docs/voxel.md)
