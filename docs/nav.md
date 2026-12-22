# Navigation and pathfinding

`quasar-nav` addresses Quasar issue **#34**. It provides general-purpose path
and navigation queries, not an agent AI framework or an ECS. For
entities that walk to a target by themselves, use the
[`Agent` component](components.md#finding-a-way), which is built on it.

## Architecture

```text
Graph trait ── astar / dijkstra ── SearchOutcome<Path>
                  │
                  └─ Grid<N, GridCell<N>> ── A* heuristic, costs, dynamic blocking
                        ├─ tilemap adapter (optional, headless)
                        ├─ spatial AABB adapter (optional)
                        ├─ physics3d capsule-baked graph (optional)
                        ├─ jobs adapter (optional)
                        └─ navmesh queries (optional, built in)
```

Games own graphs or `Grid<N>`, their agents, ways to convert world positions to cell
coordinates, and steering. `quasar-nav` returns paths and reason codes.

## Search semantics

- Generic `Graph::neighbors` supplies `Neighbor { node, cost }`.
- A* accepts a heuristic closure; Dijkstra is A* with a zero heuristic.
- 2D grids use an admissible octile heuristic; 3D/multi-dimensional grids use
  Chebyshev-max, which is admissible for the grid's step costs.
- `astar_toward` returns the way to the place nearest the goal when there is
  none to the goal itself, and `Toward::reached` says which it is.
- The open set breaks ties by `f64` total, node order then insertion sequence,
  giving deterministic paths for the same graph, options and traversal order.
- Negative/non-finite costs and invalid heuristics are ignored or replaced by
  zero; constructors validate grid dimensions/costs.
- `Path::visited` reports closed nodes; `SearchOptions` bounds visited nodes and
  total cost, and accepts an `Arc<AtomicBool>` cancellation flag. `SearchOutcome` distinguishes `Found`,
  `NotFound`, `Cancelled` and `LimitReached`.

## Grids

`Grid<2>` and `Grid<3>` store blocked flags and per-cell multiplier costs.
They support:

- 4/8-neighbor 2D or 6/26-neighbor 3D movement;
- optional corner cutting (without it, diagonal moves require both adjacent
  axis cells to be free);
- dynamic `set_blocked`/`set_cost` with a monotonically increasing `version`;
- `set_blocked_many` and spatial AABB blocking;
- line-of-sight and greedy string-pulled smoothing.

`Grid` dimensions are validated with a 16M-cell cap. A cell search can be
bounded or cancelled; a blocked start or goal returns `NotFound` immediately.

## Optional adapters

### Tilemap

`grid_from_tilemap(runtime, layer, predicate)` reads tile GIDs through
`quasar-tilemap`'s headless runtime. The dependency is default-feature-free, so
no renderer/GPU/window is pulled in. Game-specific tile semantics stay in the
caller's predicate.

### Spatial and physics

`Grid::<2>::set_aabb_blocked` marks cells covered by a `quasar-spatial` AABB.
Physics Playground computes Rapier collider AABBs, converts them to planar
spatial AABBs, and updates navigation when prop poses change. This keeps
Rapier's broad phase authoritative and uses the grid only for path planning.

### Shape-aware 3D collision

The optional `physics3d` feature adds `CollisionGrid3`, a flat XZ graph baked
from an updated `quasar-physics::dim3::CollisionWorld` and a capsule controller.
Both occupied cells and all connections use actual Rapier shape queries, so
round obstacles retain curved clearance and thin obstacles cannot be crossed
between free cell centers. `nearest_reachable` attaches real actor positions
using capsule clearance. The graph cache is immutable, capped at 262,144 cells
and must be rebaked when geometry or agent dimensions change. Ordinary grids
remain physics-free. Nightwatch demonstrates this adapter; see
[3D collision](collision-3d.md) for ownership and limitations.

### Jobs

`spawn_grid_path(pool, grid, start, goal, options)` submits a deterministic
search to a caller-owned `quasar-jobs` pool. The optional cancellation flag in
`SearchOptions` remains usable inside the job.

### Navmesh

The `voxel` feature extracts grids from `quasar-voxel` volumes.
`walkable_grid` marks open cells above solid ground with enough headroom, and
`occupancy_grid` marks solid cells as blocked. `sync_changes` applies an edit's
change events incrementally, so voxel worlds keep their navigation grids
current without rebuilding them. `walkable_grid_with_up` and
`sync_changes_with_up` take a `quasar_voxel::Up`, so "below" and "above" can
be any face or depend on position: agents stand on walls, ceilings or every
side of a cube planet (`Up::Radial`).

The `navmesh` feature provides a built-in `NavMesh` (Y-up walkable triangles):
point location, A* over the triangle adjacency graph and a funnel pass that
returns a straight path through the corridor. It has no dependencies. Quasar
does not implement Recast or navmesh generation; bake meshes externally and
pass vertices and triangles to `NavMesh::new`.

## Measured baseline

`cargo run --release -p quasar-nav --example nav_benchmark` on the development
host, 256×256 grids:

| Case | Found | Mean | p50 | p99 | Mean visited |
|---|---:|---:|---:|---:|---:|
| Easy (open) | 20/20 | 0.13 ms | 0.09 ms | 0.59 ms | 252 |
| Typical (12% blocked) | 20/20 | 4.3–5.0 ms | 4.2–4.7 ms | 5.7–6.6 ms | 13,673 |
| Difficult (28% blocked) | 20/20 | 5.5–6.8 ms | 5.4–6.9 ms | 6.7–12 ms | 22,169 |
| Unreachable barrier | 0/5 | 8.8–9.3 ms | 8.7–8.8 ms | 9.1–10.5 ms | 32,768 |
| Dijkstra (typical) | 1/1 | 10.4 ms | — | — | 57,722 |

Measured on a 4-core cloud host (December 2026). The same host ran the
earlier hash-map search at 11.8 ms typical, 15.4 ms difficult, 29.6 ms
unreachable and 44 ms Dijkstra, so flat-array search state is about 2.5–4×
faster. The open-grid case closes only the path nodes. A* matches Dijkstra's
cost while visiting fewer nodes. The random maps are adverse; single-host
observations only.

Search state: graphs whose nodes map to dense indexes (`Grid`,
`CollisionGrid3`, or any graph that implements `Graph::dense_len`,
`dense_index` and `dense_node`) keep best costs, predecessors and closed flags
in flat arrays. The arrays are zero-initialised allocations, so memory is only
committed for the part of the grid a search reaches. Other graphs use hash
maps. Both paths return identical results; a property test checks path,
cost bits and visited counts against each other.

Allocation probe (same example, `quasar_memory::CountingAllocator`; one easy and one
typical search):

| Case | Allocations | Total allocated | Peak live | Dense grid storage |
|---|---:|---:|---:|---:|
| Easy | 22 | 887 KB | 887 KB | 328 KB |
| Typical | 24 | 922 KB | 922 KB | 328 KB |

The totals include the zeroed search arrays for the whole 256×256 grid, of
which only touched pages are committed. Remaining time is split between the
binary heap and neighbour generation.

## Physics Playground integration

- Two AI agents have kinematic Rapier bodies and animated idle/move/alert state
  machines.
- A 32×32 navigation grid is rebuilt from static arena boxes and dynamic prop
  AABBs only when prop poses change, at most once every five ticks; version
  changes trigger replanning.
- Paths are smoothed, agents follow cell centers at a fixed speed, and `N`
  toggles debug path cubes.
- Headless tests assert movement, nav generation changes, debug toggling and
  deterministic replay hash behavior.

## Acceptance criteria for #34

- [x] Generic A*/Dijkstra over caller-owned graphs and 2D/3D grids.
- [x] Custom costs, heuristics, bounded searches and cancellation.
- [x] Dynamic blockers and invalidation version.
- [x] Tilemap metadata adapter without a renderer.
- [x] Optional built-in navmesh path queries, without implementing
  generation.
- [x] Path smoothing and multi-agent fixtures.
- [x] Benchmarks for large/adverse grids, headless and dependency-light.
- [x] Physics/animation demo integration and visual debug paths.
- [x] No SDL/winit/ECS/GPU requirements in the crate.
- [x] No modifications to other game repositories.

## Limitations

- Dense grids, not hierarchical/streaming navigation.
- No steering, local avoidance, flow fields or dynamic replanning policy; the
  game decides when to replan.
- Line-of-sight is conservative cell sampling; smoothed paths are not guaranteed
  to be globally optimal, only collision-free under that predicate.
- Navmesh generation is out of scope and delegated to `navmesh`/external tools.
- Cost/visited limits return `LimitReached` rather than partial paths.

## Agents in a physics world

With the feature `crowd2d` or `crowd3d`, `quasar_nav::crowd::Crowd` finds the way
for many agents through a `quasar-physics` world. It is what the `Agent`
component uses. There is no grid to fill and nothing to bake: it works out where
an agent of a size fits from the colliders, only where a search passes, and looks
again when something was built or dug away.

Each tick:

1. If `is_due` says so, call `look_2d` or `look_3d` with the physics world. A
   closure tells it what a collider is by its `user_data`: ground, a ladder, or one
   of the agents.
2. Call `update` with where each agent is, where it wants to go and what it can do.
   Searches run on your `JobPool`. For each agent you get a `Told`: its status, the
   way that is left and how fast to go, past the other agents.
3. Move them: as the `walk` of a character, as the speed of a body, or with
   `place_after`.

In a 2D world seen from the side, give an agent `falls`. Then it walks, jumps, lets
itself fall and climbs, and plans only jumps that it can make. `find_path` answers
right away, without an agent. The documentation of the module `crowd` has an
example.

## Moving goals and steering

`DistanceField::set_goals` repairs the field in place: added goals only
propagate outwards, removed goals invalidate just the cells whose route
ended at them, and a goal that moves (every route invalidated) rebuilds
into the existing buffers. Full rebuilds use a bucket queue and cached
per-cell legal-move masks (rebuilt only when the grid changes), then pick
each parent exactly as the binary-heap search would, so distances and
`next_cell` match a fresh `distance_field` bit for bit (tests compare
against a reference Dijkstra). On a 120x1x120 cave following a moving goal,
a rebuild went from 1.5 ms to 0.9 ms.

`Steering` is the horde rule on top of a field: an agent that can see its
goal walks straight at it; otherwise it heads for the furthest of the next
few cells along the field that it can see. The game supplies both
visibility tests (or uses `steer_on_grid` with `Grid::line_of_sight`).
Nightwatch's zombies share one field to the player and steer with it.
