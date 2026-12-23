# quasar-voxel

Renderer-neutral voxel volumes for block worlds, smooth deformable
terrain and block grids.

`quasar-voxel` is the core of Quasar's voxel stack (see
`docs/voxel-spec.md`). It owns data, queries and edits; extraction,
visibility, streaming and rendering live in `quasar-voxel-mesh`,
`quasar-voxel-view` and `quasar-render-voxel`.

* **Layouts:** cubic chunks with a power-of-two edge fixed at compile
  time (`Cube16`, `Cube32`, ...), monomorphised index orders.
* **Channels:** a `Schema` of typed per-voxel attributes, each stored
  uniform, paletted (with a `PalettePolicy` for exact external formats,
  including how a full palette grows),
  dense, nibble-packed or sparse.
* **Volumes and grids:** deterministic chunk maps with procedural
  `VoxelSource`s and edit deltas; `Grid`s place volumes in the world
  with `f64` transforms; a `Scene` holds many grids, and a `GridIndex` finds
  those along a ray or in a box.
* **Block catalogs:** multi-cell, 24-orientation blocks with per-face
  shapes and mount points.
* **Edits:** ordered `EditBatch`es with density brushes, change events
  and dirty-chunk tracking; deterministic `codec` encodings.
* **Queries:** DDA raycasts with tie-break policy, density hits,
  AABB overlap and sweep, `f64` per-axis box clipping and box raycasts
  against per-cell collision boxes.
* **Propagation** (a fixpoint `update`, or `remove`/`pull_in` steps for
  exact incremental rules, game-defined links between distant cells, tagged link targets and a game face order;
  over a volume channel or the game's own `LevelField` storage) and **connectivity/splitting** with pluggable rules.
* **Up:** `Up` gives a fixed or per-position (planet) up direction to
  light, navigation and far terrain.
* **`LightBrick`:** the light in and around the cells of a chunk, as a
  renderer takes it apart from the geometry.

```rust
use quasar_voxel::{Cube16, EditBatch, EditOptions, Schema, StorageKind, TieBreak, Volume};
use quasar_math::{IVec3, Vec3};

let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, 0u16);
let mut world = Volume::<Cube16>::new(schema);
let mut batch = EditBatch::new();
batch.set(block, IVec3::new(4, 0, 0), 1);
let result = world.apply(&batch, EditOptions::default());
assert!(result.dirty.contains(&IVec3::ZERO));
let hit = world
    .raycast(block, Vec3::new(0.5, 0.5, 0.5), Vec3::X, 16.0, TieBreak::default(), |_, v| v != 0)
    .unwrap();
assert_eq!(hit.voxel, IVec3::new(4, 0, 0));
```

## Using it

```toml
[dependencies]
quasar-voxel = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `voxel` feature (`quasar::voxel`).

Guide: [Voxels](../../docs/voxel.md). All crates: [docs/crates.md](../../docs/crates.md).
