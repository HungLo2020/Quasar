# Voxel library

The crates under [block worlds](block-worlds.md) can be used without components, in
your own loop or your own renderer. They store voxels, edit and query them, spread
light, turn chunks into triangles, decide what is visible and draw it. If a
`VoxelWorld` component does what you need, use that instead.

Where to start depends on what you are making:

| For | Use |
|---|---|
| A block world in your own loop | [`Voxels`](#a-running-world-in-your-own-loop), which has all the parts built in, and a [renderer](voxel-rendering.md#drawing) |
| Smooth terrain to dig in | A `Dense` density [channel](#chunks-and-channels), [brushes](#edits), the `SurfaceNetsExtractor` [mesher](#meshing), and `LodSelector` for the [distance](voxel-rendering.md#visibility-and-streaming) |
| Ships made of blocks | [`Grid`](#grids-that-move) and [`GridLight`](#light-on-moving-grids) |
| Your own block engine | [Chunks](#chunks-and-channels), [light](#light), [meshing](#meshing) and [visibility](voxel-rendering.md#visibility-and-streaming), separately |

[Voxel Drift](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-drift)
does the second and third.

## The crates

Each depends only on those above it, and you can stop at any point.

| Crate | Feature of `quasar` | |
|---|---|---|
| `quasar-voxel` | `voxel` | Chunks, block definitions, edits, raycasts, light propagation |
| `quasar-voxel-mesh` | `voxel-mesh` | Meshing: block models, merged cubes, smooth surfaces, fluids, distant terrain |
| `quasar-voxel-view` | `voxel-view` | Visibility, streaming, level of detail, GPU memory bookkeeping. No GPU calls |
| `quasar-render-voxel` | `render-voxel` | A renderer for the output of the other three |
| `quasar-voxel-world` | `voxel-world` | Light rules, staged terrain generation, moving light, and `live::Voxels`, a complete running world |

The [physics](physics.md), [pathfinding](nav.md) and [asset](asset-management.md)
crates have a `voxel` feature that connects them to this one: colliders for blocks and
smooth ground, walkable grids, and loaders for block catalogs and chunks.

The `voxel-world` feature turns on everything `live::Voxels` needs, including the
`jobs` features used below for background work. If you use the crates
by themselves, turn on `jobs` in `quasar-voxel` and `quasar-voxel-mesh`.

## A running world in your own loop

`Voxels` is what the component runs: it loads, lights, meshes and edits the world. It
doesn't need an ECS or a GPU:

```rust
use quasar::math::{IVec3, Vec3};
use quasar::voxel_world::live::{BlockSet, MeshReader, MeshUpdate, Viewer, VoxelSetup, Voxels, VoxelsConfig};

let blocks = BlockSet::from_toml(
    r##"
    [[block]]
    name = "stone"
    color = "#8a8a8a"
    "##,
)?;
let mut world = Voxels::new(VoxelSetup::new(blocks), VoxelsConfig::default());
let meshes: MeshReader = world.feed().subscribe();

let eye = Vec3::new(0.0, 40.0, 0.0);
// Each tick:
world.set_viewers(&[Viewer::new(eye, 8)]);
world.load();
world.set(IVec3::new(3, 4, 5), "stone")?;
// Each frame:
world.mesh(eye);
for (chunk, update) in meshes.take() {
    match update {
        MeshUpdate::Show { mesh: Some(mesh), .. } => { /* upload it */ }
        _ => { /* remove the chunk from your renderer */ }
    }
}
```

`load` and `mesh` work in the background, so the first meshes arrive after a few
frames. The [voxel renderer](voxel-rendering.md#drawing) draws them. A material number in a mesh is an
index into `world.blocks().tiles`, so make its `VoxelMaterials` from those.

Everything on [block worlds](block-worlds.md) about the block file, edits, saving and
your own terrain applies to it. The rest of this page is about the parts
below, for games that need to put them together differently.

## Chunks and channels

A `Volume` holds chunks. What each voxel stores is declared in a `Schema` as
*channels*, for example a block number and a light level:

```rust
use quasar::math::IVec3;
use quasar::voxel::{AIR, Cube16, Schema, StorageKind, Volume};

let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, AIR); // u16
let light = schema.derived_channel("light", StorageKind::Nibble, 0u8);
let mut world = Volume::<Cube16>::new(schema);

world.set(block, IVec3::new(3, 4, 5), 1);
assert_eq!(world.get(block, IVec3::new(3, 4, 5)), 1);
```

Chunks are cubes of 8, 16, 32 or 64 voxels (`Cube8` to `Cube64`). 16 suits block worlds
and small ships, since an edit then remeshes little. 32 suits smooth or simple
terrain, with fewer chunks and draws. The greedy mesher doesn't support 64.

| Storage | For |
|---|---|
| `Paletted` | Block numbers and other data with few different values per chunk |
| `Dense` | Values that differ everywhere, such as density |
| `Nibble` | Values from 0 to 15, such as light |
| `Sparse` | Data that few voxels have |

A chunk where all voxels have the same value stores it once, whatever the kind.

- `derived_channel` is for data that can be computed again. It isn't part of the
  saved edits.
- `coarse_channel` stores one value for each cube of 2, 4 or more voxels, for data such
  as biomes or temperature. You still read and write it with voxel coordinates.
- `channel_with_policy` controls the palette's bit widths and packing, to match an
  existing format exactly.

### Generated terrain

Give the volume a `VoxelSource` ([example](custom-voxel-worlds.md#your-own-terrain)) with
`Volume::with_source`. `ensure_chunk` generates a missing chunk on the calling
thread. While a game runs, use a `GenerationQueue`: `request` chunks, insert
those that `poll` returns each frame, and `cancel` those that left the view.
`ensure_chunks_parallel` waits for many at once, for loading screens.

`edited_chunks` lists what differs from the generated terrain and has to be saved.
`evict_generated` drops chunks that can be generated again.

For terrain with features that cross chunk borders, `quasar_voxel_world::Pipeline` runs
stages, such as shape, caves and trees, on worker threads. Each stage has a radius of
neighbors that must have finished the stages before it. A stage writes only its own
cell, so a tree is placed by every cell it reaches into. The result doesn't depend on
the number of threads.

### Fast reads

Looking up a chunk for every voxel is slow. `get_with` takes a `Cursor` that remembers
the last chunk. `dense_view` copies one channel of a box into a flat array, which suits
small maps that are read thousands of times per tick; `refresh` updates only the chunks
that changed. `snapshot` copies one chunk with a border of its neighbors, which is what
the meshers read.

## Edits

Collect changes in an `EditBatch` and apply them together:

<!-- sample:
use quasar::voxel::*;
use quasar::math::IVec3;
let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, AIR);
let density = schema.channel("density", StorageKind::Dense, -127i8);
let mut world = Volume::<Cube16>::new(schema);
let center = Vec3::ZERO; -->
```rust
let mut batch = EditBatch::new();
batch.fill(block, IVec3::new(0, 0, 0), IVec3::new(7, 0, 7), 1);
batch.brush(Brush::new(BrushShape::Sphere { center, radius: 4.0 }, BrushOp::Subtract, density));

let result = world.apply(&batch, EditOptions::default());
for chunk in result.dirty {
    // Mesh this chunk again. Neighbors that see the edit are included.
}
for change in result.changes {
    // A voxel that changed, with its old and new value.
}
```

Brushes (`Sphere`, `Box`, `Capsule`) work on smooth terrain. It is stored as density in an
`i8` channel: positive is solid, and `quantize_density` converts a distance to the
surface. With a material channel, `with_material` also paints.

### Saving and sending chunks

`quasar::voxel::codec` encodes chunks, edit batches and change lists as compact bytes. The
same content always gives the same bytes, so you can send batches to other players and
apply them there. Call `EditBatch::check` on a batch from another player first: it refuses
unknown channels and edits that are too large. `quasar_voxel_world::ColumnCodec` saves a column of chunks in any
[cell store](world.md#saving-cells).

## Queries

- `raycast` returns the first voxel your closure accepts, with its face, distance and
  point. `raycast_density` finds the smooth surface.
- `overlaps` and `sweep_aabb` test a box against solid voxels.
- `clip_axis` clips a box's movement along one axis, in `f64`. Call it per axis for
  character movement. `clip_axis_boxes` and `raycast_boxes` do the same for cells made of
  smaller boxes, such as slabs and stairs.
- `TopRules` keeps the highest cell of each column that fits a rule: where rain stops,
  where a creature can stand, what a map shows. It handles up to 8 rules at once. Your
  game stores a `ColumnTops` for each column of chunks and says what changed:

<!-- sample:
use quasar::voxel::*;
use quasar::math::IVec3;
let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, AIR);
let mut world = Volume::<Cube16>::new(schema);
let (voxel, block_count) = (IVec3::ZERO, 3);
let is_solid = |b: u16| b == 1; -->
```rust
// Rule 0: any block. Rule 1: a solid one. The world has chunk layers -4 to 19.
let rules = TopRules::<Cube16, _>::new(block_count, -4..20, |b: u16| {
    u8::from(b != AIR) | u8::from(is_solid(b)) << 1
});
let mut tops = rules.build(world.column(block, 0, 0));

world.set(block, voxel, 1);
rules.changed(&mut tops, voxel, world.column(block, 0, 0)); // after each write
rules.chunk_changed(&mut tops, 2, world.column(block, 0, 0)); // after a chunk came, went or was filled
let ground = tops.get(1, voxel.x, voxel.z);
```

  `ColumnTops::all` and `TopRules::restore` save and load them. A column takes 512 bytes
  for each rule. If your game keeps its chunks in another way than a `Volume`, give a
  function in place of `world.column` that returns the `Storage` of a chunk layer.

## Block definitions

A `BlockCatalog` describes what block numbers mean. `BlockSet`, which reads
[block files](block-worlds.md#the-block-file), contains one.

```rust
use quasar::math::IVec3;
use quasar::voxel::{BlockCatalog, BlockDef, Layer};

let mut catalog = BlockCatalog::new(); // block 0 is air
let stone = catalog.add(BlockDef::cube("stone", 0)); // material 0
let glass = catalog.add(BlockDef::cube("glass", 1).with_layer(Layer::Translucent));
let slab = catalog.add(BlockDef::cube("slab", 0).with_height(0.5));
let engine = catalog.add(BlockDef::cube("engine", 2).with_footprint(vec![IVec3::ZERO, IVec3::X]));
```

A block can have different materials per side, a shape made of boxes, collision boxes
that differ from it, light emission, a density or `mass`, and a footprint of several
cells. Use `place`, `check_place` and `remove` of the catalog for blocks with a
footprint or an `Orientation` (24 rotations), so that all their cells stay
consistent. `with_mounts` sets the sides on which a block holds on to its neighbors.

## Grids that move

A `Grid` is a volume with an `f64` position and rotation and a cell size. Scenes can
therefore be as large as a solar system, and rendering stays exact because it is
relative to the camera. A `Scene` holds many grids and casts rays in world space.

When cells are removed from a ship, `loose_pieces` finds the parts that came off, and
`Grid::split_off` moves one into a grid of its own:

<!-- sample:
use quasar::voxel::*;
use quasar::math::IVec3;
let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, AIR);
let mut ship = Grid::new(GridId(1), Volume::<Cube16>::new(schema), 1.0);
let removed: Vec<IVec3> = vec![]; -->
```rust
let pieces = loose_pieces(
    &ship.volume,
    &removed,
    |volume, cell| volume.get(block, cell) != AIR,
    |_, _, _| true, // or `BlockCatalog::connected`, to respect mounts
);
for (i, cells) in pieces.iter().enumerate() {
    let wreck = ship.split_off(GridId(100 + i as u64), cells);
}
```

Its cost depends on the size of the hole and the parts, not on the size of the ship.

`GridIndex` finds which of many bounding boxes a ray or a box meets, for grids you
keep yourself.

`Up` is the direction away from the ground: `Up::Y` for ordinary worlds, or
`Up::Radial` for a planet built of blocks, where it depends on the position. Sky light and
[walkable grids](nav.md) accept it.

## Light

`LightEngine` in `quasar-voxel-world` computes block light and sky light.
`LightConfig` sets the rules:

| Field | |
|---|---|
| `max_level` | Brightest level. 15 fits `Nibble` storage |
| `step` | The least light that is lost per cell |
| `block_channels` | 1 for white light, 3 for colored light |
| `sky` | `None` for caves and space, or a `Sky` with a direction. Full sky light falls straight down without loss if `keeps_full_strength` is set |
| `bounds` | Limits light to a box, such as the world's height |
| `order` | The order cells are visited in, to match another engine |

Your `LightProperties` says how much light each block absorbs and emits, and which of its
sides are closed. `SectionPolicy::schema` creates the matching channels. Call
`light_chunks` after chunks load and `on_edit` after blocks change; the `dirty`
chunks they return need meshing again.

### Other things that spread

The `Propagator` in `quasar-voxel` is the flood fill underneath. Use it for anything
that weakens with each step, such as heat or oxygen. Your `PropagationRules` give the cost
of entering a cell and what a cell emits.

- `add` spreads from new sources. `update` recomputes a region after sources or walls
  changed.
- `links` connects distant cells, for portals.
- If your levels aren't in a `Volume`, implement `LevelField` and `FieldRules` and use the
  methods that end in `_in`.
- Return the smallest possible cost from `min_cost` if it is above 0. It lets the fill
  skip most neighbors.

### Light on moving grids

A `GridLight` keeps the light of one ship in the ship's own cells: its lamps, how much it
shades the sky, and how far outside light gets in. None of it changes when the ship
moves, so it only has to be updated after an edit or when the ship tips onto another
side:

<!-- sample:
use quasar::voxel::*;
use quasar::voxel_world::*;
struct Rules;
impl LightProperties for Rules {
    fn opacity(&self, _: u32, _: LightKind) -> u8 { 0 }
    fn emission(&self, _: u32, _: usize) -> u8 { 0 }
}
let ship_blocks = Rules;
let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, 0u16);
let ship = Volume::<Cube16>::new(schema);
let rotation = Quat::IDENTITY;
let point = Vec3::ZERO; -->
```rust
let mut light = GridLight::new(LightConfig::default()); // keep it with the ship

// Each tick:
light.update(&ship, block, &ship_blocks, rotation.inverse() * Vec3::Y);

// Light at a point in the ship's space:
let at_seat = light.at(point).light; // red, green, blue, sky
```

`LightAt::with` combines the light of several grids at one point. The renderer
does this per pixel; see [drawing it](voxel-rendering.md#light-without-remeshing). `NearLight` lists the
chunks of the world that are close enough to a ship to matter. For large ships, `read`
and `spread` split an update so that the slow half can run on another thread.

Lamps shine through the walls of *other* grids, because each grid knows only its own
blocks. A grid whose bounding box covers more than 16,384 chunks gets no light of its own;
`is_too_large` reports that.

## Liquids

With the `liquid` feature, water and lava flow and keep their volume.
`LiquidVoxels` connects
[`quasar-liquid`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-liquid) to a
channel of a `Volume`:

```rust
use quasar::liquid::{FULL, Flow, Layout, Liquids};
use quasar::math::IVec3;
use quasar::voxel::{Cube16, LiquidVoxels, Schema, StorageKind, Volume};

let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, 0u16);
let liquid = schema.channel("liquid", StorageKind::Paletted, 0u16);
let mut world = Volume::<Cube16>::new(schema);
world.set(block, IVec3::new(8, 0, 8), 1);

let mut liquids = Liquids::new(Layout::Voxels, vec![Flow::default()]); // liquid 1
let mut space = LiquidVoxels::new(&mut world, liquid, |world, at| world.get(block, at) == 0);
liquids.pour(&mut space, [8, 5, 8], 1, FULL);
liquids.tick(&mut space, 1000); // at most 1000 cells per tick
let remesh = space.into_dirty();
```

`liquid_levels` converts a snapshot of that channel to the fill heights that
`FluidExtractor` draws. The kinds of liquid and how they react are the same as in
[tile worlds](tile-worlds.md).

## Meshing

A mesher reads snapshots of a chunk with a border of one voxel, and writes to a
`MeshBuffers`:

<!-- sample:
use quasar::math::IVec3;
use quasar::voxel::*;
let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, AIR);
let world = Volume::<Cube16>::new(schema);
let mut catalog = BlockCatalog::new();
let chunk = IVec3::ZERO; -->
```rust
use quasar::voxel::Snapshot;
use quasar::voxel_mesh::{CatalogGreedy, GreedyExtractor, GreedyOptions, MeshBuffers, opaque_table};

let mut mesher = GreedyExtractor::new(GreedyOptions { ao: true, light: false });
let mut snapshot = Snapshot::new();
let mut mesh = MeshBuffers::new();

world.snapshot(block, chunk, 1, &mut snapshot);
mesher.extract(
    &snapshot,
    None, // orientations
    None, // block light
    None, // sky light
    &opaque_table(&catalog),
    &CatalogGreedy::new(&catalog),
    &mut mesh,
);
```

| Mesher | For |
|---|---|
| `GreedyExtractor` | Full cubes. Merges faces, so it gives the fewest quads |
| `CulledModelExtractor` | Blocks of any shape, one model per block, with smooth light |
| `BevelExtractor` | Cubes with rounded, chipped edges, which can be turned. Feature `voxel-bevel` |
| `SurfaceNetsExtractor` | Smooth terrain from density, with blended materials |
| `FluidExtractor` | Liquids with sloping surfaces |
| `HeightfieldMesher`, `LayeredMesher` | [Distant terrain](voxel-rendering.md#distant-terrain) |

Keep the mesher and buffers between chunks: they reuse their memory. In a running
game, mesh on worker threads with a `RemeshQueue`, which drops results that are out of
date and returns an error for a job that panicked.

`CulledModelExtractor` takes its rules as arguments, and `CatalogModels`,
`CatalogFaces`, `VertexShade` and `CatalogLayers` are the defaults based on a
catalog. You can replace each of them:

- `ModelSource` returns a block's quads. Its `quads_in` also sees the neighbors, for
  connected textures and fences. `VariantModels` picks random variants and offsets by
  position, for grass and flowers.
- `FacePolicy` decides which faces are hidden, `ShadeSource` shades vertices, and
  `LayerRouter` picks the render layer.
- `extract_with` also calls a `CellEmitter` for each cell. `FluidCells` uses this to mesh
  liquids in the same pass.

Set `VertexShade::fine` for colored light and smooth light on slabs. It costs more per quad
and needs a [vertex format](voxel-rendering.md#your-own-vertex-format) that stores it, such as
`quasar_render_voxel::colored_light_format`.

## Checking against another implementation

If your storage or light rules must match an existing format or game,
`quasar_test::conformance` (features `test` and `voxel-world`) checks them. `sections`
checks that chunks store what a `SectionPolicy` says, and `light` compares `LightEngine` with
an independent reference for your blocks. To compare a
mesher with a reference, turn both results into bytes with `quasar_voxel_mesh::record_mesh`.

## Examples

- [`voxel-blocks`](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks)
  runs on components. `--showcase` turns on colored light, flowing water, plant variants
  and layered distant terrain, whose code is in
  [`showcase.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/showcase.rs).
- [`voxel-drift`](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-drift)
  uses the crates directly: a smooth asteroid to dig into, ships that break apart, and a
  planet of blocks to walk around on.
