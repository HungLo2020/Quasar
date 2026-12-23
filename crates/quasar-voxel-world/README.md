# quasar-voxel-world

Complete block worlds for [Quasar](../../README.md), and the parts they are made of:
block and sky light, light on moving ships, staged terrain generation, structures and
brushes.

With the `live` feature, `Voxels` is a world that loads around viewers, lights itself,
builds meshes in the background and records what was changed:

```rust
use quasar_math::{IVec3, Vec3};
use quasar_voxel_world::live::{BlockSet, Viewer, VoxelSetup, Voxels, VoxelsConfig};

let blocks = BlockSet::from_toml(r##"
    [[block]]
    name = "lamp"
    color = "#ffe0a0"
    light = 14
"##)?;
let mut world = Voxels::new(VoxelSetup::new(blocks), VoxelsConfig::default());
world.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
world.settle(); // wait until everything around the viewer is loaded

let at = IVec3::new(3, 4, 5);
world.set(at, "lamp")?;
assert_eq!(world.light(at + IVec3::X).block, 13);
```

```toml
quasar-voxel-world = { git = "https://github.com/HungLo2020/Quasar", features = ["live"] }
```

In a game with components, use `VoxelWorld` instead, from the `voxel-world` feature of
the `quasar` crate: [Block worlds](../../docs/block-worlds.md).

Guide: [Voxel library](../../docs/voxel.md)
