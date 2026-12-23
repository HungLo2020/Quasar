# Spatial queries

`quasar-spatial` finds things by position: everything in an area, the nearest
item, or what a ray hits. Use it for objects that have no collider, such as
sounds, AI interest points or items to cull. If your objects have colliders,
use the [`Physics` resource](physics.md#rays-and-overlaps) instead.

It has no components. In the `quasar` crate it is the feature `spatial`.

```rust
use quasar_spatial::{Aabb, GridConfig, Ray, SpatialGrid};

let config = GridConfig { cell_size: 8.0, ..Default::default() };
let mut grid = SpatialGrid::<2, u32>::new(config)?;
grid.insert(7, Aabb::new([0.0, 0.0], [2.0, 2.0])?);
grid.insert(8, Aabb::new([20.0, 0.0], [22.0, 2.0])?);

let near = grid.query_radius([3.0, 1.0], 5.0); // [7]
let nearest = grid.nearest([15.0, 1.0], 10.0); // id 8 at distance 5
let ray = Ray::new([-5.0, 1.0], [1.0, 0.0])?;
let hit = grid.first_ray(&ray, 100.0); // id 7, with distance and normal
```

`SpatialGrid<N, T>` works in 2 or 3 dimensions (`N`). The key `T` is any type
that is `Copy + Ord`, such as an `Entity` or an index. Coordinates are `f64`.

## Changing items

`insert` adds an item or replaces the one with the same key. For moving
objects, call `update` with the new bounds; it returns an error if the key isn't
in the grid. `remove` takes an item out.

## Queries

| Function | Returns |
|---|---|
| `query`, `query_point` | Items that touch a box or a point |
| `query_radius` | Items within a distance |
| `nearest` | The closest item, up to a maximum distance |
| `cast_ray`, `first_ray` | All items along a ray, or only the first |
| `query_frustum` | Items in a camera's view |

The `_into` versions fill a `Vec` you supply, which avoids allocating every
frame. Results come in a fixed order: by key, or by distance and then key.

All items are axis-aligned boxes, and queries test those boxes.
`Aabb::transformed_affine` gives the box around a rotated or scaled one.

For view culling, make a `Frustum` from the camera matrix with
`Frustum::from_view_projection`. A frustum has no fixed size, so
`query_frustum` also takes a box to search in. It may return a few items just
outside the view, but never misses one inside it.

## Choosing a cell size

Start with a cell size a little larger than a typical object. If cells are much
smaller than the objects, every object covers many cells; if they are much
larger, queries test too many objects. The default is 32.

Items that cover more than `max_cells_per_item` cells (4096 by default) go into a
separate list that every query checks. A few are fine; thousands of huge objects
are slow. `rebuild` changes the configuration later.

To measure your own case, adapt `cargo run --release -p quasar-spatial --example spatial_benchmark`.

## Features

With the feature `math`, `Aabb` and `Ray` convert to and from
`quasar_math::Vec2` and `Vec3`. The feature `spatial` of `quasar-physics` adds
`spatial_index`, which makes a grid of all colliders in a world.
