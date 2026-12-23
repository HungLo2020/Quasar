# Voxels

Quasar's voxel stack is four layered crates plus optional adapters. Each
layer works alone and depends only on the layers below it. The design and its
rationale are in [`voxel-spec.md`](voxel-spec.md); this page shows how to use it.

To put a world of blocks into a game, start with [Block worlds](block-worlds.md):
one component that uses all of this. Read on here to work with the layers
directly.

| Crate | Owns | Graphics? |
|---|---|---|
| `quasar-voxel` | chunks, channels, volumes, grids, scenes, block catalogs, edits, queries, propagation, connectivity, codecs | no |
| `quasar-voxel-mesh` | culled-model, greedy and Surface Nets extraction, GPU formats + WGSL decoders, translucency sorters, remesh queue | no |
| `quasar-voxel-view` | connectivity masks and visibility traversal, streaming planner, LOD selection, GPU range allocation, indirect draw lists | no |
| `quasar-render-voxel` | wgpu pipelines, paged geometry arenas, GPU culling, materials, shadows, overlays | yes |
| adapters | `quasar-physics` feature `voxel`, `quasar-nav` feature `voxel`, `quasar-assets` feature `voxel` | no |

Games with their own renderer (or their own GPU abstraction) stop at
`quasar-voxel-view`: the draw lists and range allocator use no wgpu types, and
`quasar_voxel_mesh::WGSL_FORMATS` decodes the packed formats in any WGSL
pipeline.

## Data

```rust
use quasar_voxel::*;
use quasar_math::IVec3;

let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, AIR);      // u16 IDs
let light = schema.derived_channel("light", StorageKind::Nibble, 0u8); // not part of edit deltas
let mut world = Volume::<Cube16>::new(schema);
world.set(block, IVec3::new(3, 4, 5), 1);
assert_eq!(world.get(block, IVec3::new(3, 4, 5)), 1);
```

- **Layouts.** `Cube<LOG2, Order>` fixes the chunk edge (8 to 64) and the
  index order (`Xzy`, `Xyz`, `Yzx`) at compile time. `Cube16` and `Cube32`
  are first-class.
- **Channels.** A channel can be uniform, dense, paletted, nibble or sparse.
  Uniform chunks cost no per-voxel memory. `channel_with_policy` takes a
  `PalettePolicy` (`FastPalette` or `ThresholdPalette` with `BitPacking`)
  when a game must match an external palette format bit for bit. A full
  palette grows by appending (`PaletteGrowth::KeepOrder`, first-use order) or,
  with `PaletteGrowth::Compact`, by rebuilding it from the voxels in index
  order with unused entries dropped, as formats that re-encode a palette on
  resize do.
- **Lower-resolution channels.** `schema.coarse_channel(name, kind, default,
  shift)` stores one value per `2^shift` voxels along each axis (`shift` 2:
  one per 4x4x4 block, 64 per 16³ chunk) for data that changes slowly, such
  as biomes, temperature, moisture or pathing cost. Reads, writes, edits,
  snapshots and the codec still use voxel coordinates; a write sets the
  whole coarse cell. Visibility and collision need full-resolution channels.
- **Sources.** `Volume::with_source` attaches a deterministic `VoxelSource`.
  `ensure_chunk` generates missing chunks, and with the `jobs` feature
  `ensure_chunks_parallel` does the same on the job pool, waiting for every
  chunk. `GenerationQueue` starts the same jobs without waiting: `request`
  a chunk, `poll` finished ones (in coordinate order) each frame and insert
  them, `cancel` chunks that left the view. Use it when a large view
  streams, so a frame never stalls on terrain. `edited_chunks` is the delta
  to persist or replicate. `evict_generated` drops chunks that can be
  regenerated, and `evict_generated_at` drops only the listed ones (cheaper
  when a column leaves the view).
- **Snapshots.** `Volume::snapshot(channel, coord, pad, &mut snap)` copies a
  chunk plus a border of neighbour voxels into a reusable flat buffer. Every
  extractor reads snapshots.

## Edits

```rust
let mut batch = EditBatch::new();
batch.fill(block, IVec3::new(0, 0, 0), IVec3::new(7, 0, 7), 1);
batch.brush(Brush::new(BrushShape::Sphere { center, radius: 4.0 }, BrushOp::Subtract, density));
let result = world.apply(&batch, EditOptions::default());
// result.dirty: chunks to remesh, including neighbours whose snapshots changed.
// result.changes: ordered (cell, old, new) events for gameplay, nav and physics.
```

Batches, change lists and chunks have deterministic binary encodings in
`quasar_voxel::codec`, which suits replication. Density is `i8` scaled by
`DENSITY_SCALE`, and positive values are solid.

## Blocks and grids

- `BlockCatalog` holds `BlockDef`s: per-face materials and shapes, a layer
  (opaque, cutout, translucent or custom), emission, multi-cell footprints
  and mount points. `place` and `remove` keep footprints consistent across
  the block, part and orientation channels (`BlockChannels`). `connected`
  checks mount-point connectivity.
- `Orientation` covers the 24 axis rotations.
- `Grid` is a volume with an `f64` `GridTransform` and a cell size.
  `Grid::split_off` moves one connected component into a new grid (cutting a
  ship in half). `split_check` or `components` find the components.
  `loose_pieces(volume, changed, solid, connected)` finds only what an edit
  cut off: it searches outward from the changed cells on all sides at once and
  stops when they meet, so a hole in a large grid costs what is around the hole.
- `Scene` holds many grids. World-space raycasts and box queries look up which
  grids are in the way in a `GridIndex` and are transformed into those.
  `GridIndex` works alone too: give it a box for each of a game's own things
  (`moved_bounds` turns a grid's box into the world), and it lists those
  `along_ray`, nearest first, or `in_box`. Rendering rebases grid transforms to the camera
  in `f64` (`GridTransform::camera_relative`).

## Queries and propagation

- `Volume::raycast` finds the first solid voxel with a `TieBreak` policy.
  `traverse` visits every cell along a ray and lets a callback decide hits,
  for shapes smaller than a cell. `raycast_density` refines hits to the surface.
  `overlaps` and `sweep_aabb` do AABB collision against solid cells.
  For character movement, `clip_axis` clips a box's move along one axis in
  `f64` (exact at world scale, touching cells within an epsilon don't
  block); `clip_axis_boxes` does the same against per-cell collision boxes
  (`DAabb`, relative to the cell: slabs, stairs, fences up to one cell
  tall extra), and `raycast_boxes` hits those boxes with the exact distance,
  face and point (`BoxHit`). Axis order, step-up and ground snapping stay in
  the game.
- `Propagator` floods light-like values through a `u8` channel. The game's
  `PropagationRules` decide cost and emission, reading the volume through a
  `Cursor` so repeated lookups stay in one chunk. A `QueueDiscipline` decides
  visit order. `add` seeds new light, and seeds equal to the current level
  re-spread into newly loaded neighbours. `update` recomputes the region
  after opacity or emission edits and matches a full rebuild, also when the
  edit makes a cell block light it used to pass on (list the target of a link
  too when the cell it starts from was edited). `sky_seeds` seeds sky
  light down columns. A game that must reproduce another engine's
  incremental results exactly (even path-dependent ones) drives the steps
  itself: `remove` clears seed cells and their dependants by a `Dependency`
  rule (`LevelBelow`, `NotAbove` or `ExactCost`) and refills, and `pull_in`
  re-spreads the neighbours' light into given cells.
  Light that jumps between cells that aren't grid neighbours (portals,
  linked chunks, teleporting pipes) comes from `PropagationRules::links`:
  after each write it may `raise`, `set` or `clear` other cells through a
  `LinkSink`, and `skip` names a face the linked cell must not spread back
  through. Removal runs the same hook, so linked light clears with its
  source. A link may also carry a `tag`: the propagator keeps it with the
  target's queue entry and passes it to `PropagationRules::cost_tagged`
  when light leaves that cell (0 for ordinary cells), so a game can let
  light leave a linked cell as if it were empty. `PropagationRules::faces`
  sets the order every neighbour walk visits faces in (default `Face::ALL`);
  with links the result can depend on which neighbour reaches a cell first,
  so a game matching another engine sets that engine's order.
  **Game-owned storage.** The same propagator runs over any `LevelField`, so
  a game whose levels live in its own format (packed 4-bit layers that its
  save files and network packets read, layers it leaves out for empty
  sections, several channels in one array) needs no copy into a `Volume`.
  The field says which chunks are `loaded`, `get`s a level (`None`: nothing
  stored there, read as 0) and `set`s one (returning the old level, or
  `None` to refuse, e.g. a layer it will not create); its `Layout` names the
  chunk shape for `PropagationStats::dirty`. The rules implement
  `FieldRules<TheField>` (the same methods as `PropagationRules`, reading
  the game's blocks through the field), and `add_in`, `update_in`,
  `remove_in` and `pull_in_in` take the field. The `Volume` calls are these
  over `VolumeField` (a `u8` channel), with identical results. Implement
  `FieldRules` and `PropagationRules` on different types: their method
  names match.
  **Step by step.** `run` (and `run_in` for a `LevelField`) takes the removal
  and spread queues themselves, as `QueueEntry`s: a cell, its level, the
  faces it spreads through (`FaceMask`), a tag and whether to raise the cell
  first. It clears, then spreads, always first in, first out. Use it to match
  an engine that queues directions, to light the edge of one chunk only, or to
  clear and dirty as little as possible.
  **Speed.** Three optional hints help most.
  `min_cost()` is the least any step can cost, so neighbours that are bright
  enough already are skipped before their cost is looked up, and cells too dim
  to light a neighbour are not queued.
  `LevelField::CREATES_LAYERS = false` says `set` never makes storage where
  `get` finds none, so the propagator does not try.
  `LevelField::enter(cell)` and `get_step(cell, face)` let a field find the
  chunk once per cell and then move by index offsets while a step stays inside
  it. By default they are a plain `get`. `cost` is asked only for
  steps that could raise a level. `set_dirty_order(DirtyOrder::FirstWrite)`
  lists dirty chunks as they were first written instead of sorted, and
  `DirtyOrder::None` leaves them out for a field that notes its own.
  `propagation_benchmark` compares all this with a loop written by hand for
  one storage format, in terrain and among scattered blocks: about 1.0 to
  1.05 times its time, with the same writes in the same order.
- `Up` says which way is up: `Up::Fixed(face)` (`Up::Y` for most worlds) or
  `Up::Radial { center }` for a cube planet, where each cell's up is the axis
  it lies furthest along from the centre (the least corner of cell `center`). `at(cell)` gives a face for grid
  rules and `vector(point)` a smooth direction for cameras and physics.
  `quasar-voxel-world` sky light, `quasar-nav`'s walkable grids and
  `FarTerrain::facing` take it, so planets and wall-walking worlds use the
  same stack as flat ones.

### Liquids

Feature `liquid` has water and lava that keep their amount: `LiquidVoxels` lets
[`quasar-liquid`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-liquid/README.md)
flow through a channel of a `Volume`, and tells which chunks to draw again.
`liquid_levels` turns amounts into the heights that `FluidExtractor` draws. The
rules and the file of kinds are those of
[2D worlds](tile-worlds.md#water-lava-and-honey).

## Meshing

| Extractor | Use | Policies |
|---|---|---|
| `CulledModelExtractor` | per-block model quads; the parity-capable path | `ModelSource`, `FacePolicy`, `ShadeSource`, `LayerRouter`, `IterationOrder`, `CellEmitter` |
| `GreedyExtractor` | full-cube terrain, fewest quads | `GreedyMaterials`, `GreedyOptions` (AO, light) |
| `SurfaceNetsExtractor` | density volumes, material blending, LOD skirts | `SmoothOptions` |
| `FluidExtractor` | liquids stored as a kind and a level per cell | `FluidOptions`, `FluidStyle` per kind |

Extractors write to a `MeshSink`. `MeshBuffers` collects quads and smooth
triangles per layer, and `CountingSink` only counts them. They then pack to
GPU formats: `PackedQuad` (12 B per plain axis quad; one with a tint or its
own texture coordinates needs a `ModelVertex`), `ModelVertex` (20 B per
vertex) and `PackedSmoothVertex` (16 B per vertex). `PlaneSorter` and
`CentroidSorter` order translucent quads for a camera, from the quads or from
compact `SortKey`s (a point on the plane, the normal and the centre, 36 bytes
a quad) that a mesher can keep instead of whole quads. `Quad::facing()` gives
the axis direction a quad faces, from its corners, or `None` when it is not in
an axis plane. With the `jobs`
feature, `RemeshQueue` meshes dirty chunks on the job pool and drops results
for stale revisions; a mesher that panics comes back as an error for its chunk.

**Fluids.** `FluidExtractor` reads a fluid-kind channel (0 for none) and a
level channel (1 to `FluidOptions::max_level`, default 8). Each top corner
takes the average height of the cells around it (empty cells count as 0,
opaque blocks are skipped; full height when one has the same fluid above),
so pools are flat, flows slope down to a thin edge and falls join the pool
below. Flat tops use the kind's `still` material, sloped ones `flowing` with
texture coordinates turned downhill; sides and bottoms appear only against
cells that are neither the same fluid nor opaque. Spreading the fluid is
the game's simulation (for example `quasar-voxel`'s propagator with its own
rules).

**Position-aware models.** `ModelSource::quads_at` receives the block's
world voxel position (the default ignores it). `VariantModels` wraps any
model source: `.variants(block, &[(weight, model)])` picks a library model
by weight and `.jitter(block, max)` moves the block's quads by up to `max`,
both from `position_hash(position, seed)`, so a block keeps its look when
its chunk remeshes. Jittered quads are never culled.

**Neighbour-aware models, per-cell emitters, colours and payloads.** The
extractor asks `ModelSource::quads_in(&CellContext, out)`, which defaults
to `quads_at`. A `CellContext` has the cell's block, orientation, world and
snapshot positions and reads the padded snapshots around it
(`block_at(offset)`, `orientation_at`, `light_at`, `neighbour(face)`), for
connected textures, fences and panes, or liquid corners.
`CulledModelExtractor::extract_with(.., emitter, sink)` also calls a
`CellEmitter` for every cell in the same walk, air included: `before` and
`after` the cell's model quads, writing to the same sink, so a game's
marker quads and liquids interleave with the models per layer exactly as
a mesher that emits everything per cell orders them. `FluidCells` is that
emitter for `FluidExtractor` (which also offers `extract_cell` for one
cell). `ModelQuad::colors` (an RGBA8 colour per vertex, for baked model
colours or blended biome tints; `ShadeSource` may set `Quad::colors` too)
and `ModelQuad::user` (a `u64` Quasar never reads: a block id for shader
packs, material flags) are copied to the output `Quad`.

**Fine shading.** The compact `Quad::ao` (0 to 3) and `Quad::light` (a
nibble each of block and sky light) fit Quasar's packed formats. Set
`VertexShade { fine: true, .. }` to also fill `Quad::fine` with a
`FineShade`: smooth light with its fractions (an average of 15, 14, 14 and
13 is 14, of 15, 0, 0 and 0 is 3.75), coloured block light from
`CulledInput::colour_light` (red, green and blue channels, e.g. from
`quasar-voxel-world`'s RGB light), and inset faces such as a slab's top
shaded between their own cell and the cell in front by depth. Read
`Quad::fine_shade()`, which falls back to the compact values. A game's own
vertex format or `MeshSink` keeps the precision; it is off by default
because it costs time per quad.

**Parity.** To reproduce a reference mesher, implement its rules as policies
for `CulledModelExtractor`. Then record both outputs with
`quasar_test::recording::Recording` (feature `voxel`) and `quasar_voxel_mesh::record_mesh`,
and diff them. `Recording::compare` reports the first differing byte.

## View

- `chunk_connectivity` computes a 15-bit `Connectivity` mask per chunk. A
  `VisibilityGraph` traverses the masks for cave-style occlusion culling with
  an injectable `TraversalPolicy`. The default `FrustumPolicy` combines a
  `ChunkFrustum` with a range check. The graph keeps chunks as dense nodes,
  each linked to its six face neighbours (links are updated as chunks are
  set and removed), so a traversal walks node to node like a hand-written
  section graph: no hashing or coordinate arithmetic per step, and each
  node's traversal state (mark, queue index, payload, mask) in one 16-byte
  record. Nodes are stored in bricks of 4 x 4 x 4 chunks, so neighbours
  stay in nearby memory however chunks load. `TraversalPolicy::admit` is asked
  at most once per chunk per traversal. At radius 32 in a 384-block world a
  traversal visits about 11,000 chunks in about 0.5 ms. The policy also
  picks each chunk's exits (`exits(chunk, entered, travelled,
  connectivity)`, asked when the chunk is dequeued; the default
  `standard_exits` follows connectivity from the entry faces and never steps
  back), so camera-relative rules such as outward faces or angle masks fit.
  With `accumulate_entries` a chunk reached again before it is dequeued adds
  the new entry face, which keeps concave openings visible.
  `traverse_from(seeds)` starts from several chunks in a given order, each
  with its entry faces, for a camera above, below or outside the loaded
  world; `admit_seed` lets the camera's own chunk skip `admit`.
  `set_with(chunk, connectivity, payload)` stores a game `u32` with the
  mask (an index into the game's own section array). The hooks' `_with`
  forms (`admit_with`, `exits_with`, `admit_seed_with`) get it, and
  `traverse_into(seeds, policy, &mut visits)` returns each `Visit` with its
  payload, so a policy never has to look a chunk up by its coordinates.
  `traverse_each(seeds, policy, |visit| ...)` hands over each visit as it
  happens, which is cheapest for a game that keeps its own list.
  After a traversal `reach(chunk)` says whether it was visited, refused by
  `admit` or not reached, for later passes that need every chunk the
  traversal touched. `cargo run --release -p quasar-voxel-view --example
  traversal_benchmark` runs a camera-relative policy over 65 x 65 x 24 and
  33 x 33 x 24 section worlds and checks the visits against a hand-written,
  slot-linked traversal (run in alternating order): identical visits, 1.0x to
  1.15x its time, with a frustum policy and with one that costs next to
  nothing, with and without link-time optimization; `--check` (in the full
  checks) fails above 1.3x. Starting a traversal costs well under a
  microsecond. What is left is mostly the policy reading game data for every
  chunk it is asked about: use the coordinates the hooks are given instead of
  looking them up through the payload, and pack small per-chunk facts (which
  faces have geometry, for example) into the payload's spare bits. Mark policy hooks and their helpers `#[inline]`
  if they live in another module than the call to the traversal.
  Adding or removing a chunk costs the same small amount every time, and a
  traversal does no upkeep, so streaming causes no long frames:
  `streaming_walk_benchmark` moves such worlds slab by slab and reports the
  longest step.
- `StreamingPlanner` turns viewers and budgets into ordered lists of chunks to
  load and unload, the nearest to any viewer first.
- `LodSelector` picks octree nodes for density volumes, with two-sided
  hysteresis and seam faces for skirts. `sample_lod` and
  `downsample_majority` build coarse data.
- `RangeAllocator` and `PagedArena` allocate GPU geometry ranges and delay
  frees until a submission completes. `DrawList` builds indirect commands in
  wgpu's layout.

## Rendering

`quasar_render_voxel::VoxelRenderer` draws on a caller-owned device inside
the caller's encoder:

1. `set_grid` sets each grid's transform, which is all that moving one takes.
   One renderer draws any number of grids. `set_grid_look` gives a grid its own
   corner shade, sky brightness, least light and shadows (`GridLook`); the
   others look like the pass's `VoxelShading`. A game's own vertex or fragment
   program reads them with `grid_look(in.grid)`.
2. `upload` sends meshed chunks, and `remove` drops them. Freed ranges are
   reused once the GPU finishes the frames that used them. In a live loop,
   call `submitted(gpu, prepared.submission)` after submitting and
   `retire_completed(gpu)` each frame. Headless tools use `wait_and_retire`.
3. `prepare` runs once per frame, with the camera, shading and options.
   Frustum culling runs on the GPU into multi-draw-indirect where the adapter
   supports `INDIRECT_FIRST_INSTANCE`, and falls back to the CPU otherwise.
4. The pass draws opaque, cutout, translucent (sorted, back to front) and
   overlays in one command buffer. `set_visible_chunks` restricts a grid to a
   visibility traversal's result. Record lists and GPU cull input are cached
   until geometry or filters change, so a static scene costs one plane upload
   and one dispatch per frame.
5. `prepare_depth` renders voxel shadow casters into a `quasar-render-3d`
   `ShadowTarget` layer.

**Face-direction groups.** With `VoxelRendererConfig::face_groups` (default
off), `upload` keeps each opaque and cutout layer's quads grouped by the way
they face (`-X, +X, -Y, +Y, -Z, +Z`, then the rest), each
group its own draw record (`DrawKey::facing`) with its own bounds. Per chunk a
pass draws a `+X` group only while the camera is beyond the group's lowest `x`
(`DrawRecord::faces_camera`), and so on; the rest are always drawn. In open
terrain that skips about half the quads before the vertex stage, on the CPU
path and in the GPU cull pass alike. It only skips faces the rasteriser would
cull anyway, so it applies to layers that cull back faces (opaque; the
built-in cutout layer is double-sided) and never changes a pixel.
`VoxelPassOptions::face_groups` (and `VoxelGeometryPass::face_groups`)
switches it off for a pass, and `VoxelStats::facing_culled` counts the groups
the CPU skipped. Translucent layers stay one sorted range. The cost is draws:
up to seven records per chunk layer instead of one, each its own indirect draw
on the GPU-culled path, so turn it on where vertex work dominates (many quads
per chunk), not for small chunks with few quads. `upload_encoded` always keeps
the groups the game gives.

### Light without new geometry

Light is baked into geometry when it is meshed. For light that changes while
the blocks stay the same, such as on a ship that flies into a cave, give the
renderer the light of each cell instead:

```rust
for chunk in light.take_changed() {
    let key = ChunkKey { grid, chunk, level: 0 };
    match light.brick(chunk) {
        Some(brick) => renderer.set_chunk_light(gpu, key, &brick)?,
        None => _ = renderer.clear_chunk_light(key),
    }
}
```

`LightBrick` holds red, green, blue and sky light for the cells of a chunk and
those around it. `quasar-voxel-world` makes it for
[moving grids](voxel-world.md#light-on-ships-and-other-moving-grids) and for
the world; `LightBrick::from_fn` makes it from anything else. It is used until
`clear_chunk_light` or `remove`, on every kind of geometry, and it looks the
same as smooth baked light. As baked light it shows with
`VoxelShading::voxel_light`.

Your own programs get the same light in every chunk, moving or not, baked or
not: `in.light` (block and sky light of the grid itself) and
`surface_light(in, normal)` (red, green, blue and sky light on the spot that is
drawn, with that of other grids). Programs in GLSL or
SPIR-V read the storage buffer at binding 11 of group 0: words 6 and 7 of an
instance are one more than the place of its first word there (0 for baked
light) and the edge of the chunk. `LightBrick::words` tells what is in them.

### Light from one grid on another

`set_light_reaches` lets the light of a grid count on what is around it: its
lamps shine on the others, and it takes their sky light. Set it when a grid
comes or goes or its chunks change; moving a grid needs only `set_grid`.

```rust
renderer.set_light_reaches(vec![
    // The ship, on everything.
    LightReach { of: ship, on: None, chunks: light.chunks(), sky: Some(up_in_ship) },
    // The world, on the ship.
    LightReach { of: world, on: Some(ship), chunks: around_ship, sky: None },
]);
```

Only chunks with light from `set_chunk_light` count, so give it the world's
chunks around the ship too. There can be 128 of them. The work is done for each
pixel, and only on grids that something reaches: a world with nothing in it is
drawn as fast as without.

### Game vertex formats

The built-in quad formats hold a position, normal, UV, material, AO, a light
pair and a tint. A game that needs more per vertex (a block id for a shader
pack, a mid-texture coordinate, a tangent, wind sway weights) supplies its own
format with `VoxelRenderer::with_vertex_format`:

```rust
let format = VoxelVertexFormat::new(14, WGSL, |quad: &Quad, words: &mut Vec<u32>| {
    for p in quad.positions {
        words.extend([p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]);
    }
    words.extend([u32::from(quad.material), quad.user as u32]);
});
let renderer = VoxelRenderer::with_vertex_format(&gpu, materials, config, format)?;
```

`Quad::user` carries whatever the game's `ModelQuad::user` held (a block id
here) and `Quad::colors` a colour per vertex, so the format can write them
without a side table.

`encode` writes exactly `words_per_quad` words per quad (translucent quads keep
their words and are reordered when sorted, never re-encoded). `WGSL` defines
`fn custom_vertex(quad: u32, corner: u32, instance: u32) -> VertexOutput`: it
reads `geometry[quad * CUSTOM_WORDS + i]`, places the corner with
`place(instance, position, normal)` and fills `uv`, `material0`/`material1`,
`ao`, `light` and `tint`. Corners are in the quad's own order (triangles
`0 1 2` and `0 2 3`). `VertexOutput.custom` (interpolated `vec4<f32>`) and
`custom_flat` (flat `vec4<u32>`) carry anything else to a fragment program
(`VoxelPassOptions::programs`). GPU culling, sorting, shadows and depth passes
work unchanged. With a custom format every quad uses it; smooth surface-net
geometry keeps the built-in format. `UploadStats::custom_quads` counts them.

**Encoding on meshing workers.** `upload` encodes on the calling thread. A
game whose meshers already write final words hands them over instead with
`VoxelRenderer::upload_encoded(gpu, key, placement, &[EncodedLayer])`: the
render thread only copies them into the geometry pages. An `EncodedLayer` is a
layer's `words`, its `groups` (`FaceGroup { facing, quads, min, max }`: runs
of quads in word order, bounds in chunk-local voxel units, one run per
direction) and, for translucent layers, one `SortKey` per quad so Quasar can
sort back to front (leave `sort_keys` empty to draw in upload order or set it
with `set_translucent_order`, or `set_translucent_variant_order` for a
[variant](#shader-pack-geometry-passes)). `EncodedLayer::new` makes a single ungrouped
run. `VoxelVertexFormat::encode_layer(layer, &quads)` and `encode_mesh(&mesh)`
build them from quads with the same grouping `upload` uses; the format is
`Send + Sync`, so a worker can hold a clone. Wrong word counts or a direction
given twice are refused.

Voxel Blocks' showcase format (`examples/voxel-blocks/src/showcase.rs`, 24
words per quad) is a complete example: it stores `Quad::fine_shade()` per
corner (red, green, blue and sky light, AO), swaps corners for `flipped`
quads, and tints each vertex with the block light's colour where it
outshines the sky. A quad's `flipped` flag asks for the other diagonal:
start the corners one on.

### Shader-pack geometry passes

`VoxelPassOptions::programs` swaps the fragment stage of the normal frame.
A shader pack that draws terrain several times a frame (a shadow pass from
the light, the main G-buffer pass, extra passes) records each one with
`VoxelRenderer::prepare_pass(gpu, &VoxelGeometryPass)`. The renderer keeps
owning geometry, instances and grid transforms; the pass brings the rest:

- `camera`: the pass's own view and projection (the light's for shadows).
- `targets`: up to 8 colour attachments (`PassTarget { view, format,
  clear }`) and an optional `Depth32Float` `depth` with a clear flag. With
  no colour targets the pass is depth only.
- `layers`: a `VoxelProgram` for the solid, cutout and translucent layers
  (a layer without one is not drawn), each with its own render state:
  `blend` per attachment, `alpha_cutoff` (the `ALPHA_CUTOFF` constant),
  `depth_write`, `depth_compare` and `cull` (`None` for double-sided water
  or foliage).
- `bind_groups`: the pack's bind groups and layouts, bound as groups 1, 2 and
  so on, up to the device's `max_bind_groups` (uniforms, shadow maps, earlier
  targets, noise). Group 0 holds the renderer's resources (listed on
  `VoxelGeometryPass`), so programs from another system keep their own sets,
  moved up by one.
- `order`: `None` culls against the pass's camera and draws translucent
  chunks back to front; `Some(keys)` draws exactly those chunks in that
  order, for packs and engines that sort themselves.
  `VoxelRenderer::set_translucent_order(gpu, key, order)` fixes the order of
  one chunk's translucent quads until its next upload.
- `sequence`: like `order`, across layers and variants. Each
  `DrawStep { chunk, layer, variant }` is drawn exactly where it stands in
  the list, so a game that draws class by class, each class in its own chunk
  order, gets the same winner where faces of two classes lie at equal depth.
  Geometry that is not listed is not drawn. Set `order` or `sequence`, not
  both.
- `variants`: programs for single variants of a layer (`LayerVariant
  { layer, variant, program }`), for games with more material classes than
  three layers. The variant is a small number the game picks per
  `EncodedLayer` (`with_variant(n)`, default 0), and a chunk may hold several
  per layer. A variant without an entry uses the layer's program; one listed
  with `None` is not drawn. Variants with equal programs and render state
  cost nothing extra: neighbours in the draw order share a draw call as if
  they were one variant. `Layer::Custom` layers get their programs here
  and are drawn by a `sequence` only.
- `face_order`: with `order` or `sequence`, the order of a chunk's
  face-direction groups (default `-X, +X, -Y, +Y, -Z, +Z`; quads facing any
  other way last). Groups that cannot face the pass camera are still skipped
  (`face_groups`).
- `quad_indices`: the corners of each quad's two triangles (`QuadIndices`,
  default `0 1 2, 0 2 3`). The first corner of a triangle gives `flat`
  varyings their value, and on some rasterizers decides pixels exactly on the
  diagonal. Set it when a pass must match another renderer pixel for pixel.

`ProgramSource` and `PassTarget` are `quasar-render-3d`'s, shared with its
`RecordRenderer` for weather, sky and other batches in the same targets.

A WGSL program (`ProgramSource::Wgsl`) is appended to the voxel shader. It may
define `fn vs_program(v: VertexOutput) -> VertexOutput`, which runs after the
built-in vertex decode for every stream (shadow distortion, waving leaves,
water displacement), and `@fragment fn fs_program`, which writes every
target. With neither it draws like the built-in pass. Complete GLSL stages
(`ProgramSource::Glsl`, feature `glsl`) and SPIR-V (`ProgramSource::SpirV`,
feature `spirv`) go through naga with the same bindings (`set = 0` and
`set = 1`). Their `gl_VertexIndex` is four times the quad's index in the
geometry page plus the corner (0 to 3), or the vertex's index in a smooth
mesh.

A pass culls on the CPU (GPU culling stays with `prepare`), but it does not
cost one call per draw: neighbours in the final order that share a program and
a geometry page go out together as one `multi_draw_indexed_indirect`. The
order never changes, so long stretches of one variant are cheapest: 4,000
steps in four stretches are four calls and take about 0.35 ms to prepare
(`pass_benchmark`). `VoxelStats` counts the calls (`indirect_batches`,
`direct_draws`) and the draws that shared one (`batched_draws`).
`CullMode::Cpu`, and devices without `INDIRECT_FIRST_INSTANCE`, draw one by
one. Call `ProgramSource::shared()` on programs that you use every frame, so
that long sources are hashed once instead of in every pass.

A pass with an `order` or `sequence` is remembered under its `label`. While
the list, the programs and all chunks stay the same, the next pass with that
label draws from what is remembered: 12,000 steps take about 0.03 ms to
prepare then, and 0.9 ms after a change. `VoxelStats::reused_draws` says how
many draws were taken over. Give each pass of a frame its own label. A pass
that skips face groups (`face_groups`, for programs that cull back faces)
depends on the camera and is worked out every time.

wgpu checks every indirect draw before it goes out, also in release builds.
That took another 0.2 ms for those 12,000 draws on the same machine. Start the
game with `WGPU_VALIDATION_INDIRECT_CALL=0`, or leave
`InstanceFlags::VALIDATION_INDIRECT_CALL` out of the `flags` of the
`InstanceDescriptor` you hand to `FrameSurface::for_window_with_descriptor`
or make your own `Gpu` from, to skip the check. Do that only if all indirect
arguments are Quasar's or your own and known to be right: without the check
wrong ones reach the driver.

### Far terrain

Ground beyond the loaded area draws as coarse heightfield tiles:

- `quasar_voxel_view::FarSelector` covers the area around the camera with a
  quadtree of square tiles (level 0 is one chunk column, each level doubles).
  A tile is a generic level-of-detail area: the selection doesn't care
  whether it holds a heightfield or several vertical runs per column. A
  tile splits while part of it is loaded or its `FarPolicy` wants finer
  detail there (`wanted_level(tile, camera)`, smaller is finer). The default
  policy is the config's `split` rule (camera within `split` tile sizes of
  the tile's edge); `LogDistancePolicy` picks the level on a log scale of
  the distance to the tile's centre, clamped to a minimum and maximum
  level. Tiles never overlap each other and leave no holes; they skip the
  loaded columns unless the policy's `exclude_loaded` is false (the game
  then hides the overlap itself). `FarPolicy::admit(tile)` (default: every
  tile) limits far terrain to an area that isn't the ring square: it is
  asked parent first, and `false` drops the tile and everything under it
  without splitting it or changing its neighbours, so a tile partly inside
  a circular view limit, a finite map or a streamed region is drawn whole
  at its level. A shown tile that stops being admitted goes at once, like
  one that left the ring.
- `update_ready(camera, loaded, ready)` swaps tiles only when they have
  their data: a tile and the tiles that replace it (its split children, or
  the tile they merge into) swap together once every new one is ready, so
  streaming never flashes holes. It returns the swaps, the wanted tiles to
  fetch (nearest first) and how many old tiles are held. With
  `FarConfig::recenter` above 0 the ring of root tiles moves only when the
  camera is that many root-tile sizes outside the ring's centre tile, so
  roots don't change every time the camera crosses a tile edge.
- `quasar_voxel_mesh::HeightfieldMesher` meshes a tile from a
  `ColumnSampler` (surface height, top and side materials per cell): top
  faces merged along rows, side faces toward lower neighbours, and skirts on
  the tile border so tiles of different levels meet without cracks. Quads
  pack as `PackedQuad`s.
- `quasar_voxel_mesh::LayeredMesher` meshes columns with several solid
  spans instead, for terrain one height per column can't show: overhangs,
  arches, cave mouths, floating islands, tree crowns. A `LayerSampler`
  appends each cell's `Segment`s (`bottom..=top` with top, side and bottom
  materials); every span gets its top, its exposed bottom and the parts of
  its sides the neighbouring column leaves open. Span ends round to whole
  cells; a thin span keeps one, unless the span below already fills it. Border sides get skirts (openings reach
  `skirt` cells lower and a band under each top is always drawn), and tiles
  are cut into vertical `LayeredSlice`s of `LAYER_SLICE` cells, so any world
  height packs as `PackedQuad`s. The sampler can read the game's generator,
  loaded chunks or its own saved far-terrain store.
- `quasar_render_voxel::FarTerrain` keeps the tiles on their own grid as LOD
  geometry (`ChunkKey::level`, placement scale `2^level`), meshing the
  nearest tiles first within a per-update budget. Old tiles stay until all that
  replace them are meshed. `update` takes a
  `ColumnSampler`, `update_layered` a `LayerSampler` (each slice is its own
  key, `chunk.y` = slice index). Tiles lie on the grid's XZ plane with
  columns rising along +Y; `FarTerrain::facing(renderer, grid, config, up,
  origin)` turns them to rise along any face (one per side of a cube planet),
  and `local_camera` maps a camera into tile coordinates.

Voxel Blocks shows it with `--far N` (add `--far-layered` for layered
columns with tree crowns); `tests/render.rs` there checks retained
terrain (no uploads without edits, one edit re-uploads only its chunks), that
GPU-culled and CPU fallback frames are identical, and golden images of both.

Lighting reuses `quasar_render_3d::LIGHTING_WGSL`, so voxels and meshes are
lit identically. `OverlayBox` draws selection outlines and ghost previews.

## Adapters

- **Physics** (`quasar-physics`, feature `voxel`): `VoxelGrid` is ground or a
  ship of blocks to collide with, with rays and weight. `smooth_trimesh` makes
  the shape of smooth ground. See [Voxel world](physics.md#voxel-world).
- **Navigation** (`quasar-nav`, feature `voxel`): `walkable_grid` and
  `occupancy_grid` extract pathfinding grids. `sync_changes` updates them
  from edit events.
- **Assets** (`quasar-assets`, feature `voxel`): `CatalogLoader` (JSON block
  catalogs) and `ChunkLoader` (codec chunk files).

## Examples and benchmarks

- `examples/voxel-blocks`: a block world in the classic style.
  `--showcase` shows the optional features on this page in one place:
  red, green and blue block light filtered by tinted glass and water
  (`LightRules` per colour channel over the propagator), drawn with fine
  shading through a game vertex format (`showcase::vertex_format`); water
  meshed by `FluidExtractor` that falls and spreads; grass tufts and flowers
  with `VariantModels` variants and offsets; a biome map in a coarse channel
  (`shift` 2) that tints the grass; and layered far terrain. The garden it
  builds sits under a rock arch made with the editor's `voxel.sculpt`
  brush (`tests/editor/arch.actions`). `--night` darkens the sky so block
  light shows.
- `examples/voxel-drift`: a Space Engineers-style asteroid and ship, plus a
  small cube planet you can land on and walk round (`G`, or `--walk`). The
  planet's grid uses `Up::Radial`: moss grows on whichever face is up for
  each cell, sky light comes in from every side (`Sky { up }`) while tunnels
  stay dark apart from glowing crystals, and the walker's gravity, heading
  and camera follow the local up over the edges between faces. A lander
  hovers over the ground and turns, and its lamp and shadow turn with it.
- `cargo run --release -p quasar-voxel --example voxel_benchmark -- --check`
- `cargo run --release -p quasar-voxel --example propagation_benchmark -- --check`
- `cargo run --release -p quasar-voxel --features liquid --example liquid_benchmark -- --check`
- `cargo run --release -p quasar-voxel-mesh --example mesh_benchmark -- --check`
- `cargo run --release -p quasar-render-voxel --example render_benchmark -- --check`
  (needs a GPU)
- `cargo run --release -p quasar-render-voxel --example pass_benchmark -- --check`
  (needs a GPU)

The benchmarks print JSON. `--check` fails when a target from
`voxel-spec.md` §11 is missed, after retries and normalisation for machine
load (`quasar_profile::micro`; see §11). The examples print settle, tick and prepare
timings and can write them as JSON (`--benchmark-file`).

## Partial-height blocks

`BlockDef::with_height(h)`, `with_bounds(min, max)` and `BlockDef::partial`
make a single-cell block occupy a box inside its cell, such as slabs,
cut-away walls a top-down camera sees over, and pedestals. Face shapes are
derived from the box:

- A face covering the whole cell side is `Full`.
- A partial face on the cell boundary gets a shape id shared by equal
  rectangles, so two equal walls cull each other, including when rotated.
- An inset face never hides anything and is never hidden.

The default `CatalogModels` meshes the box (rotated with the block), and
`BlockDef::bounds` gives collision code the height. voxel-blocks' slab is a
`with_height(0.5)` block.

## Voxels with meshes

See [3D effects](effects-3d.md#voxels-and-meshes-on-one-scene) for
`HybridFrame`, which orders voxel and render-3d passes on one `SceneTarget`
and reports voxel submissions.

## Bevelled blocks

`BevelExtractor` (in `quasar-voxel-mesh`, feature `bevel`) meshes full-cube blocks with
chamfered edges and chipped corners that follow the neighbourhood: only
edges and corners whose adjoining faces are all open are cut, each lattice
point's depth comes from a seeded hash and the largest bevel scale of the
blocks around it (so neighbours' cuts meet), and corners stay sharp where a
cut would expose a neighbour's face. The result is closed and outward
facing (tests check every edge is shared). A per-block policy returns
`None` to leave a block to another extractor, `Some(0.0)` for a flat cube
or `Some(scale)` for a bevel; faces take block and sky light from the cell
in front. Give `BevelInput::orientation` if blocks are turned. Voxel Blocks' `--sculpted` style bevels stone and ore this way.

## Dense read views

`Volume::dense_view(channel, min, max)` copies one channel of a box into a
flat array: reads are O(1) with no chunk hashing or palette unpacking, which
suits small fixed maps queried thousands of times a tick (collision, line
of sight, nearest-ore scans). `DenseView::refresh` re-copies only chunks
whose revision changed, and `set` mirrors a write the game also made.

## Emissive masks

`MaterialDef::with_emissive_mask(colour, layer)` makes a texture-array
layer scale a material's emission per texel (with triplanar mapping on
smooth surfaces), so ore flecks or lava cracks glow while the rest of the
block does not. Voxel Blocks' crystal ore uses it.
