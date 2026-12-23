# quasar-nav

Reusable A*/Dijkstra pathfinding over caller-owned graphs, 2D grids, 3D voxel
grids, optional tilemap metadata and an optional `navmesh` adapter. It knows no
ECS, renderer or global world. With the feature `crowd2d` or `crowd3d`, a
`Crowd` finds the way for agents in a `quasar-physics` world and steers them
past each other, without a grid or a baked map.

```toml
quasar-nav = { path = "crates/quasar-nav" }
# Optional layers
# features = ["jobs", "spatial", "tilemap", "navmesh", "physics3d", "voxel"]
```

## Core APIs

- `Graph` + `Neighbor`: generic caller-owned weighted graph.
- `astar`, `dijkstra`: deterministic open-set tie-breaking, cost/visited limits
  and optional atomic cancellation.
- `Grid<N>` / `GridCell<N>`: N-dimensional grid with per-cell costs, diagonal and
  corner-cutting policy, dynamic blocking, version invalidation and ray-like
  line-of-sight.
- `find_path`, `find_path_dijkstra`, `find_smoothed_path`: grid searches. The
  last keeps only the corners of the way.
- `DistanceField`: the way to the nearest goal from every cell at once, for any
  number of agents (a flow field), repaired when goals or cells change.
- `Steering`: what one agent on such a field heads for next.
- `crowd::Crowd` (`crowd2d`, `crowd3d`): agents that find their way through a
  `quasar-physics` world and go around each other.
- `smooth_path`: generic greedy string-pulling with caller line-of-sight.
- `spawn_grid_path` (`jobs`): optional background search on `quasar-jobs`.
- `grid_from_tilemap` (`tilemap`): consume tile GIDs from `quasar-tilemap`
  without enabling its renderer.
- `set_aabb_blocked` (`spatial`): convert `quasar-spatial` AABBs into blocked
  cells.
- `navmesh_support` (`navmesh`): walkable triangles, and straight paths through them.

```rust
use quasar_nav::{Grid, GridCell, SearchOptions};
let mut grid = Grid::<2>::new([16, 16])?;
grid.set_blocked(GridCell::new2(8, 7), true)?;
let path = grid.find_path(
    GridCell::new2(0, 0),
    GridCell::new2(15, 15),
    SearchOptions::default(),
).path().unwrap();
assert_eq!(path.nodes.first(), Some(&GridCell::new2(0, 0)));
# Ok::<(), quasar_nav::NavError>(())
```

## Search behavior

- A* uses octile distance for 2D grids and Chebyshev-max for N>2; arbitrary
  graphs supply their own heuristic.
- Ties are broken by node order then insertion sequence, so results are stable.
- Negative/non-finite edge costs and invalid heuristics are ignored/converted to
  zero; costs must be finite and non-negative.
- A blocked start/goal returns `NotFound` without searching.
- `Path::visited` reports closed nodes; `SearchOptions { max_visited, max_cost,
  cancel }` bounds adverse searches.
- Every change gives a grid a new `Grid::version`, and no two different grids
  have the same one; agents can replan only when it changes.

## Tilemap, spatial and physics integration

- `grid_from_tilemap(runtime, layer, predicate)` reads `quasar-tilemap` tiles and
  never pulls in its renderer feature.
- `set_aabb_blocked` blocks every cell that a `quasar-spatial::Aabb<2>` reaches
  into.
- To plan around physics bodies, convert their collider bounds to
  `quasar-spatial` boxes and block those cells. The default `quasar-nav` build
  does not depend on Rapier.
- With optional `physics3d`, `CollisionGrid3` bakes nodes and swept-capsule edges
  against a caller-owned `quasar-physics::dim3::CollisionWorld`. Thin obstacles
  and curved surfaces use their actual collision shapes. Nightwatch demonstrates
  deterministic routing and capsule steering. Re-bake after geometry changes;
  the graph is flat XZ at one fixed feet height, capped at 262,144 cells. See
  [3D collision](../../docs/collision-3d.md). No agent or world ownership is imposed.

## Voxel worlds

The `voxel` feature builds grids from `quasar-voxel` volumes:
`walkable_grid` (open cells over solid ground with headroom),
`occupancy_grid` (solid cells blocked) and `sync_changes` to repair them from
edit change events. `walkable_grid_with_up` and `sync_changes_with_up` take a
`quasar_voxel::Up`, so agents can stand on walls, ceilings or every side of a
cube planet.

## Optional navmesh

The optional `navmesh` feature provides `NavMesh`: walkable triangles with
edge adjacency, point location (closest floor when several overlap), A* over
triangles through the crate's own search, and a funnel pass that returns a
straight path. It adds no dependencies. Quasar does not generate navigation
meshes; bake them in an external pipeline (Recast, a level editor, a brush
compiler) and pass vertices and triangles to `NavMesh::new`.

## Measured baseline

`cargo run --release -p quasar-nav --example nav_benchmark` measures searches
on 256×256 grids. The results are in [docs/nav.md](../../docs/nav.md#measured-baseline).

## Verification

```sh
cargo test -p quasar-nav
cargo test -p quasar-nav --all-features
cargo clippy -p quasar-nav --all-targets --all-features -- -D warnings
```

Tests cover generic graph optimality, unreachable goals, dynamic blocking,
weighted costs, corner policy, smoothing, 3D voxel paths, cancellation,
visited limits, random-grid A*/Dijkstra equivalence, multi-agent determinism,
tilemap metadata, spatial AABBs, jobs and navmesh adapters.

## Limitations

- Grids are dense arrays capped at 16M cells; very large worlds need streaming
  chunks or hierarchical graphs (not yet provided).
- No hierarchical pathfinding or navmesh generation.
- A grid's line of sight knows cells, not shapes; the optional physics adapter
  uses actual swept-capsule clearance.
- Path smoothing is greedy and preserves the path endpoints.
- A limited cost makes the search return `LimitReached` when an edge would
  exceed the budget and the goal was not reached.
