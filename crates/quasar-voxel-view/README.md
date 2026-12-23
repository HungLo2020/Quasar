# quasar-voxel-view

Decides what to load, draw and keep in GPU memory for the voxel worlds of
[Quasar](../../README.md). It makes no GPU calls, so you can use it with your own
renderer.

- `visibility`: which chunks the camera can see, leaving out caves behind solid ground
- `streaming`: which chunks to load and unload around viewers
- `far`: tiles for the ground beyond the loaded chunks
- `lod`: level of detail for smooth terrain
- `residency` and `draw`: ranges in large GPU buffers and indirect draw commands

```rust
use quasar_math::{IVec3, Vec3};
use quasar_voxel_view::{StreamBudget, StreamingPlanner, Viewer};

let planner = StreamingPlanner::new(StreamBudget { max_loads: 8, max_unloads: 32 });
let loaded: Vec<IVec3> = Vec::new();
let plan = planner.plan(16, &[Viewer::new(Vec3::ZERO, 6)], &loaded);
assert_eq!(plan.load.len(), 8); // the nearest chunks first
```

```toml
quasar-voxel-view = { git = "https://github.com/HungLo2020/Quasar" }
```

Guide: [Voxel library](../../docs/voxel.md)
