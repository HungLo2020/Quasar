# Physics and collision integration

`quasar-physics` addresses Quasar issue **#33**. It is a thin, optional adapter
over **Rapier 0.36** (`rapier2d` / `rapier3d`), not a custom collision or
rigid-body implementation.

Games on the engine layer add `Body`, `Collider` and `Character` components
instead of using the wrappers below: see
[Game components](components.md#physics) (crate `quasar-systems`).

## Why Rapier

Rapier already provides a mature broad phase, narrow phase, impulse solver,
joints, CCD, character controllers, query pipelines, filtering and event
channels. Reimplementing any of those would duplicate a well-tested engine and
risk incompatible behavior. Quasar's layer therefore focuses on:

1. caller-owned world construction;
2. a bounded fixed-step policy;
3. collision-only worlds;
4. event collection through Rapier's own handler;
5. ergonomic array-based raycasts;
6. optional `quasar-spatial` AABB/index conversion;
7. preserving direct access to every Rapier API.

No renderer, window, ECS, editor or application runner is a dependency. Asset
data is an optional integration behind `model-assets`.

## Features and default build

| Feature | Default | Effect |
|---|---|---|
| `dim2` | yes | Compile Rapier 2D integration |
| `dim3` | no | Compile Rapier 3D integration (opt in) |
| `dynamics` | yes | Compile the Quasar fixed-step wrappers and event stepping |
| `events` | yes | Collect Rapier collision/contact-force events |
| `model-assets` | no | CPU bounds, structural selection and explicit cylinder fitting; enables dim3 |
| `spatial` | no | `quasar-spatial` AABB conversion and collider index construction |
| `enhanced-determinism` | no | Forward Rapier's cross-run determinism feature |
| `voxel` | no | `voxel3`: worlds and ships of blocks to collide with, what they weigh, and shapes of smooth ground; enables dim3 |

The default build compiles only Rapier 2D (`rapier2d`/`parry2d`); `rapier3d` is
opt-in. Enable `dim3` to add 3D, and disable `dim2` explicitly for 3D-only
builds so both engines are not compiled. Collision-only use does not require
`dynamics`, `events` or `spatial`.

```sh
cargo tree -p quasar-physics -e normal                     # rapier2d only
cargo tree -p quasar-physics -e normal --no-default-features --features dim2
cargo tree -p quasar-physics -e normal --no-default-features --features dim3
```

The default change is a workspace semver-minor behavior change: existing
`quasar-physics` users keep 2D dynamics and events; 3D users must opt in.

## Crate structure

```text
common:
  StepConfig / WorldConfig<D> / StepReport / PhysicsEvents / PhysicsError
dim2:
  CollisionWorld ── Rapier PhysicsWorld (colliders, broad/narrow phase)
  PhysicsWorld   ── Rapier PhysicsWorld + fixed stepping + event queue
  rapier2d       ── re-exported for advanced use
dim3:
  same structure with rapier3d
```

Both wrappers implement `Deref`/`DerefMut` to Rapier's `PhysicsWorld`. That is
the primary escape hatch: Quasar adds policy and convenience without hiding
Rapier's sets, handles, builders, query pipelines, joints or character
controllers.

### Collision-only path

`CollisionWorld::new()` creates colliders and a query pipeline. `update()` calls
Rapier's `detect_collisions` (broad/narrow phase) without integrating bodies.
`add_collider`, `remove_collider`, ray/shape/point queries, sensors and events
work without the `dynamics` feature. A `CollisionWorld` still uses Rapier's
container type internally, but no rigid-body stepping is performed by the
Quasar API.

### Explicit 3D geometry

`Shape3`/`PlacedShape3`, `RigidPose3`, `Bounds3` and `CapsuleController3` are
collision-only helpers. They share validated shape/pose data across rendering,
movement, rays and optional navigation, while all collision algorithms remain
Rapier/Parry. Optional `model-assets` consumes decoded CPU model data without
loading files or creating automatic triangle meshes. See
[3D collision](collision-3d.md) for shape selection, scaling and Nightwatch.

### Dynamics path

`PhysicsWorld::new(WorldConfig)` validates gravity and step configuration, sets
`IntegrationParameters::dt`, and exposes:

- `step_fixed()` — exactly one fixed step;
- `advance(frame_delta)` — clamped accumulation with `max_substeps`;
- `drain_events()` — collision/contact-force events;
- `raycast` / `raycast_filtered` — arrays in, `RayHit` out;
- `spatial_index()` — optional `quasar-spatial` snapshot.

The caller owns the world, inserts bodies/colliders with Rapier builders and can
use any Rapier joint, CCD, sensor or character-controller API.

## Stepping and determinism

`StepConfig` defaults to 1/60 s, a 0.25 s maximum frame delta and 8 substeps.
Fixed steps above 0.25 s are rejected. `advance()` reports
`StepReport { steps, simulated_seconds, saturated }`; when the substep cap is
reached, leftover time is discarded to avoid a spiral of death. `saturated` makes
that explicit.

For replay, one game tick should call exactly one `step_fixed()`. Rapier is
deterministic for a fixed build/feature set/platform/step sequence, not across
arbitrary platforms or feature combinations. `enhanced-determinism` forwards
Rapier's stronger floating-point policy at a performance cost. `quasar-sim`
remains responsible for input journals and state hashes; this crate does not
own game snapshots.

## Collision layers, sensors and events

Quasar re-exports Rapier's `Group`, `InteractionGroups`, `InteractionTestMode`,
`QueryFilterFlags`, `ActiveEvents`, `CollisionEvent` and `ContactForceEvent`.

- Collision groups are set on colliders with Rapier's `.collision_groups(...)`.
- Query filtering uses `QueryFilter` (exclude self, sensors, groups, predicate).
- Sensors use `.sensor(true)` and `.active_events(ActiveEvents::COLLISION_EVENTS)`.
- `events` uses Rapier's `ChannelEventCollector` and drains into
  `PhysicsEvents<CollisionEvent, ContactForceEvent>`.

Events are opt-in per collider in Rapier; touching is only reported when at
least one collider has the relevant active-event flag.

## `quasar-spatial` integration

With the `spatial` feature:

```text
Rapier ColliderSet
  → collider_bounds() / spatial_index()
  → quasar_spatial::SpatialGrid<N, u64>
  → region/radius/frustum/nearest/ray queries
```

Keys are `(generation << 32) | index` from Rapier handles. This index is a
snapshot for non-physics systems; Rapier's broad phase remains the physics
authority. There is no reverse dependency: `quasar-spatial` does not depend on
physics.

## Integration recipes

### Tile-based 2D game

Use a `CollisionWorld` or `PhysicsWorld` with static cuboid colliders for tiles
and a dynamic/kinematic body for the player. Queries can use collision groups for
player/enemy/trigger layers. Tilemap-specific collision remains game-owned;
`quasar-physics` does not force a tile representation.

### Voxel world

With the `voxel` feature, `voxel3::VoxelGrid` is a world or a ship of blocks to
collide with. It is what the `VoxelWorld` component uses, and it works with any
way of keeping blocks:

- `set_chunk` says what is solid in a chunk of 16³ cells, and what it weighs:
  `Solid::of` and `VoxelMass::add_chunk` ask you about each cell. A cell can be
  solid in part, such as a slab (`Cell::Part`), or in several boxes, such as a
  stair (`Cell::Parts`). Call it again for each chunk that changed.
- `VoxelGrid::in_world` is ground. Each step, `follow` takes all things that
  move, and `build` makes colliders near them. So a world can be any size. Where
  nothing is loaded, `follow` says who has to wait.
- `VoxelGrid::over` is ground made of blocks that you keep yourself, without a
  second copy. Your `BlockSource` answers what is solid in a chunk or a cell,
  and it is asked only about what is near something that moves, or on a ray. Say
  which chunks `changed`, instead of calling `set_chunk`.
- `VoxelGrid::on_body` is a ship: a grid on a body of yours, with all its
  colliders. After `build`, `set_weight` gives the body the weight of its blocks:
  how much, where its middle is and how hard it is to turn. Call `settle` after
  each step, so that rays find it.
- `dim3::move_bodies` takes bodies to another `PhysicsWorld` with their speed,
  colliders and the joints between them, and `go_along` tells a ship's grid.
  Nothing is built again.
- `cast`, `is_near` and `is_in_box` see every block, also where there are no
  colliders.

Nothing catches on the seams between blocks or chunks, and only the chunks that
changed are made again. For smooth ground, `voxel3::smooth_trimesh` makes the
shape for a collider from a Surface Nets mesh. `examples/voxel-drift` has ships
and smooth ground without the ECS.

A game made of Quasar's components needs none of this: a `VoxelWorld` with
`whole` and a `Body` is such a ship. See
[Ships and other things made of blocks](block-worlds.md#ships-and-other-things-made-of-blocks).
For ground of your own among components, there is
[`SolidBlocks`](block-worlds.md#ground-that-the-game-keeps-itself).

### Walking characters

`PhysicsWorld::walk` moves a character for one fixed step, in 2D and in 3D. It
is what the `Character` component uses. The character is a collider, usually a
capsule, on a body of the kind `kinematic_position_based`:

```rust
use quasar_physics::dim3::{PhysicsWorld, WalkState, Walker};
use quasar_physics::rapier3d::prelude::*;

let mut world = PhysicsWorld::default();
world.insert_collider(ColliderBuilder::cuboid(10.0, 0.5, 10.0), None);
let start = Vector::new(0.0, 1.5, 0.0);
let body = world.insert_body(RigidBodyBuilder::kinematic_position_based().translation(start));
let player = world.insert_collider(ColliderBuilder::capsule_y(0.5, 0.4), Some(body));

let mut walker = Walker::default();
let mut state = WalkState::default();
// Each fixed step:
walker.walk = Vector::new(3.0, 0.0, 0.0);
if state.on_ground {
    state.jump = 5.0;
}
world.walk(player, &walker, &mut state, |_| false);
world.step_fixed();
```

`Walker` says where it wants to go and what it can do: the steepest slope, the
highest step, and how heavy it is when it pushes things. It rides on moving
bodies, dynamic ones too, keeps their speed when it jumps or walks off
(`WalkState::carried`), lands on `ONE_WAY` colliders from above, climbs, and swims in
the `WalkLiquid` that you give it. The last argument says which sensors are
ladders. `WalkState` is what it keeps from one step to the next. `walk` returns
how far it went by itself and what it touched.

The 3D playground demonstrates walking, jumping, pushing dynamic boxes and
raycast interaction. In a `CollisionWorld`, which has no bodies, use
[`CapsuleController3`](collision-3d.md); Rapier's own
`KinematicCharacterController` stays reachable too.

## Reference demos

- `examples/nightwatch`: named authoritative prop definitions, individual barrel
  cylinders, compound workbench, capsule movement/hits and optional
  `quasar-nav/physics3d` swept-edge navigation. Headless needs no GPU or decoder.


- `examples/falling-sand`: cellular sand with static Rapier obstacles, one
  dynamic ball and `quasar-spatial` obstacle/ball queries.
- `examples/physics-playground`: kinematic first-person player, dynamic blocks
  and bouncing balls, collision filtering, a sensor trigger, raycast kicks,
  frustum culling and Rapier + `quasar-spatial` integration.

```sh
cargo run -p falling-sand
cargo run -p falling-sand -- --headless --ticks 300 --autoplay
cargo run -p physics-playground
cargo run -p physics-playground -- --headless --ticks 300 --autoplay
```

## Measured cost

`cargo run --release -p quasar-physics --example physics_benchmark`, 501
bodies/colliders, 600 steps:

| Workload | Mean step | Total |
|---|---:|---:|
| 2D | 89.5 µs | 53.7 ms |
| 3D | 154.8 µs | 92.9 ms |

2,000 array raycasts averaged 0.23 µs (2D) and 0.15 µs (3D). This is a single
host/scene and excludes rendering. Rapier does not expose portable heap totals;
use an allocator profiler for memory measurements. `quasar-spatial` separately
reports approximate retained bytes.

## Acceptance criteria for #33

- [x] Reusable 2D/3D shapes and transforms through Rapier/Parry.
- [x] Overlap, ray and shape queries and collision-only worlds.
- [x] Optional trigger/contact events.
- [x] Collision-only path without renderer/audio/window/GPU or the Quasar
  dynamics wrapper.
- [x] Bounded fixed-step dynamics with explicit determinism caveats.
- [x] Collision filtering/layers and measured scaling.
- [x] Game-defined collision layers, terrain adapters and independent worlds.
- [x] Stable `quasar-spatial` and `quasar-sim` integration points without
  circular dependencies.
- [x] Headless collision/raycast/contact fixtures in 2D and 3D, including
  degenerate/non-finite inputs.
- [x] Documentation for tile, voxel and FPS integration without changing those
  games.
- [x] Demos runnable with ordinary `cargo run`, headless reproduction and native
  Vulkan rendering.

## Limitations

- Rapier's high-level API is evolving; the workspace pins `0.36.x`. Quasar
  re-exports Rapier to keep advanced users on the same version.
- `advance()` is not a replay API.
- Contact-force event content is Rapier's; Quasar collects and exposes it but
  does not reinterpret impact semantics.
- The demos use simple shapes and first-person character control; they are
  reference integrations, not production game frameworks.
- No ECS, scene graph, serialization format or editor owns physics state.
