# quasar-voxel-mesh

Turns voxel chunks from [`quasar-voxel`](../quasar-voxel/README.md) into triangles for
[Quasar](../../README.md) or your own renderer. There are meshers for block models,
merged cubes, smooth terrain, liquids and distant ground, and compact vertex formats
with WGSL code to decode them.

```rust
use quasar_math::IVec3;
use quasar_voxel::{BlockCatalog, BlockDef, Cube16, Schema, Snapshot, StorageKind, Volume};
use quasar_voxel_mesh::{CatalogGreedy, GreedyExtractor, GreedyOptions, MeshBuffers, opaque_table};

let mut catalog = BlockCatalog::new();
let stone = catalog.add(BlockDef::cube("stone", 0));
let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, 0u16);
let mut world = Volume::<Cube16>::new(schema);
world.set(block, IVec3::new(3, 4, 5), stone);

// A chunk with a border of one voxel.
let mut snapshot = Snapshot::new();
world.snapshot(block, IVec3::ZERO, 1, &mut snapshot);
let mut mesh = MeshBuffers::new();
GreedyExtractor::new(GreedyOptions { ao: true, light: false }).extract(
    &snapshot, None, None, None,
    &opaque_table(&catalog), &CatalogGreedy::new(&catalog), &mut mesh,
);
assert_eq!(mesh.quad_count(), 6);
```

```toml
quasar-voxel-mesh = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | |
|---|---|
| `jobs` | `RemeshQueue`, which meshes on worker threads |
| `bevel` | `BevelExtractor`, for cubes with cut edges and corners |

Guide: [Voxel library](../../docs/voxel.md)
