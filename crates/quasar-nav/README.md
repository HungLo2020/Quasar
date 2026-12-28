# quasar-nav

Pathfinding for [Quasar](../../README.md): A* on grids and your own graphs, flow
fields for hordes, navigation meshes, and agents that find their way through a
physics world. It works without the rest of the engine.

```rust
use quasar_nav::{Grid, GridCell, SearchOptions};

let mut grid = Grid::<2>::new([16, 16])?;
grid.set_blocked(GridCell::new2(8, 7), true)?;
let path = grid
    .find_path(GridCell::new2(0, 0), GridCell::new2(15, 15), SearchOptions::default())
    .path()
    .unwrap();
assert_eq!(path.nodes.first(), Some(&GridCell::new2(0, 0)));
```

```toml
quasar-nav = { git = "https://github.com/HungLo2020/Quasar" }
```

No features are on by default.

| Feature | |
|---|---|
| `crowd2d`, `crowd3d` | `Crowd`: many agents in a `quasar-physics` world, without baking. `Link`s lead over gaps, through doors and portals |
| `terrain` | Landscapes from `quasar-terrain` for the 3D `Crowd` |
| `water` | The 3D `Crowd` keeps out of deep water from `quasar-outdoors` |
| `navmesh` | Paths over a triangle mesh. With `crowd3d`, `Crowd::mesh` makes one from a physics world |
| `serde` | Write and read a `NavMesh` |
| `physics3d` | Bake a grid from 3D colliders |
| `tilemap`, `voxel`, `spatial` | Fill grids from tile maps, voxels and boxes |
| `jobs` | Search on a `quasar-jobs` pool |

In the `quasar` crate, `nav` is this library and `navigation` adds the `Agent`
component.

Guide: [Pathfinding](../../docs/nav.md)
