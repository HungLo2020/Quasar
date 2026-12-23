# quasar-spatial

A spatial hash grid for [Quasar](../../README.md), in 2D and 3D: find the
objects in an area, the nearest one, or what a ray or a camera sees. It works
without the rest of the engine.

```rust
use quasar_spatial::{Aabb, GridConfig, SpatialGrid};

let mut grid = SpatialGrid::<2, u32>::new(GridConfig::default()).unwrap();
grid.insert(7, Aabb::new([0.0, 0.0], [2.0, 2.0]).unwrap());
grid.insert(8, Aabb::new([20.0, 0.0], [22.0, 2.0]).unwrap());

assert_eq!(grid.query_radius([3.0, 1.0], 3.0), vec![7]);
assert_eq!(grid.nearest([15.0, 1.0], 10.0).unwrap().id, 8);
```

```toml
quasar-spatial = { git = "https://github.com/HungLo2020/Quasar" }
```

The feature `math` adds conversions to `quasar-math` vectors. For objects with
colliders, `quasar-physics` already has rays and overlap queries.

Guide: [Spatial queries](../../docs/spatial.md)
