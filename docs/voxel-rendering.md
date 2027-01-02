# Voxel rendering

How to get voxel meshes on the screen without the `VoxelWorld` component: deciding
which chunks are visible, drawing them with `quasar-render-voxel`, and changing the
vertex format and shaders. The [voxel library](voxel.md) page covers storing chunks
and turning them into meshes.

## Visibility and streaming

These parts of `quasar-voxel-view` produce lists and offsets, and leave GPU work to you
or `quasar-render-voxel`.

`VisibilityGraph` finds the chunks that can be seen from the camera, and leaves out caves
behind solid ground:

<!-- sample:
use quasar::math::{IVec3, Mat4};
use quasar::voxel::*;
let mut schema = Schema::new();
let block = schema.channel("block", StorageKind::Paletted, 0u16);
let world = Volume::<Cube16>::new(schema);
struct Opaque;
impl quasar::voxel_view::ConnectivityPolicy<u16> for Opaque {
    fn opaque(&self, block: u16) -> bool { block != 0 }
}
let (view_projection, camera, camera_chunk, chunk) = (Mat4::IDENTITY, Vec3::ZERO, IVec3::ZERO, IVec3::ZERO); -->
```rust
use quasar::voxel_view::{ChunkFrustum, FrustumPolicy, VisibilityGraph, chunk_connectivity};

let mut graph = VisibilityGraph::new();
let mut scratch = Vec::new();

// When a chunk loads or changes. `Opaque` says which blocks hide what is behind them.
let sides = chunk_connectivity(&world, block, chunk, &Opaque, &mut scratch);
graph.set(chunk, sides);

// Each frame:
let frustum = ChunkFrustum::new(view_projection, 16, camera, 512.0);
let visible = graph.traverse(camera_chunk, &FrustumPolicy { frustum: &frustum, connectivity: true });
```

If the camera can be outside the loaded chunks, start with `traverse_from` and several
chunks. Implement `TraversalPolicy` for other rules. `set_with` stores a number with
each chunk, such as an index into your own array, which your policy and the results
then receive.

A game that keeps one traversal for many frames, for example of a wider view than the
camera's, doesn't have to start over for each chunk that arrives. `extend_each` carries
on from the chunks that were added or opened up, and reports only what came into sight.
It returns `false` when a new traversal is needed, such as after a visited chunk was
removed. Its documentation says which policies it suits; `FrustumPolicy` can miss a few
chunks with it.

- `StreamingPlanner` lists which chunks to load and unload around viewers, nearest first.
  For priorities, budgets and tickets, use [world streaming](world.md).
- `LodSelector` picks octree nodes for smooth terrain. `sample_lod` fills a node with
  coarse data, and `SmoothOptions::seam_faces` adds skirts that hide the cracks between
  levels.
- `PagedArena` and `DrawList` keep track of what lies where in large GPU buffers, for
  your own renderer. `quasar_voxel_mesh::WGSL_FORMATS` is the shader code
  that decodes the packed vertex formats.

## Drawing

`VoxelRenderer` draws any number of grids into the same targets as the [3D
renderer](render-3d-library.md), with the same lights and shadow maps.

<!-- sample:
let (gpu, target): (quasar::frame::Gpu, quasar::frame::RenderTarget) = todo!();
let (mesh, chunk, camera): (quasar::voxel_mesh::MeshBuffers, quasar::math::IVec3, VoxelCamera) = todo!();
let lighting: quasar::render_3d::Lighting<'_> = todo!(); -->
```rust
use quasar::render_voxel::*;
use quasar::voxel::{GridId, GridTransform};

let materials = VoxelMaterials::solid_colors(&gpu, &[[120, 120, 120, 255]])?;
let mut renderer = VoxelRenderer::new(&gpu, materials, VoxelRendererConfig::default())?;

// When a grid appears or moves:
let grid = GridId(1);
renderer.set_grid(grid, GridTransform::default(), 1.0);

// When a chunk was meshed:
let placement = ChunkPlacement::new(chunk * 16);
renderer.upload(&gpu, ChunkKey::new(grid, chunk), placement, &mesh)?;

// Each frame:
let prepared = renderer.prepare(
    &gpu, &target, &camera, lighting, None, // shadows
    &VoxelShading::default(), &VoxelPassOptions::default(),
)?;
gpu.queue.submit([prepared.commands]);
renderer.retire_completed();
```

Moving a grid needs only `set_grid`. `remove` drops a chunk. Call
`retire_completed` once a frame: it lets the renderer reuse memory that the GPU is done
with, and without it memory grows. It doesn't wait for the GPU. Geometry lies in pages of `VoxelRendererConfig::page_bytes`
(32 MB). New chunks go into the fullest page with room, and pages that become empty are
released, except one of each kind of geometry. `geometry_memory` tells how much is used and held. Frustum culling runs on the GPU where that is supported.

- `VoxelMaterials::new` takes square pictures and a list of `MaterialDef`s with tint,
  emission and an emission mask.
- `set_visible_chunks` limits a grid to the result of the visibility graph.
- `set_grid_look` gives a grid its own sky brightness, corner shade and shadows.
- `VoxelPassOptions::overlays` draws outlines and placement previews.
- `prepare_depth` draws voxels into a shadow map of the 3D renderer.
- `VoxelRendererConfig::face_groups` skips faces that point away from the camera before the
  vertex stage. It helps when chunks have many quads and costs extra draws otherwise, so
  measure it. Programs of your own that draw upside down, with y turned down, set
  `VoxelProgram::front_face` to `Cw` and keep `cull: Some(Face::Back)`: that is how the pass
  knows which faces it may skip.

To mix voxels and meshes in one frame, add each pass to a `HybridFrame`. It puts them in
the right order (shadows, opaque, decals, translucent, effects, post-processing) and
returns an error if a pass is added too late.

### Light without remeshing

Light is normally part of the mesh. For light that changes while the blocks don't, as on a
ship that flies into a cave, give the renderer the light of each cell:

<!-- sample:
use quasar::math::IVec3;
use quasar::render_voxel::{ChunkKey, LightReach, VoxelRenderer};
use quasar::voxel::{Cube16, GridId};
use quasar::voxel_world::GridLight;
let (gpu, mut renderer, mut light): (quasar::frame::Gpu, VoxelRenderer, GridLight<Cube16>) = todo!();
let (ship, world, up_in_ship, around_ship): (GridId, GridId, Vec3, (IVec3, IVec3)) = todo!(); -->
```rust
for chunk in light.take_changed() {
    let key = ChunkKey::new(ship, chunk);
    match light.brick(chunk) {
        Some(brick) => renderer.set_chunk_light(&gpu, key, &brick)?,
        None => _ = renderer.clear_chunk_light(key),
    }
}
renderer.set_light_reaches(vec![
    // The ship's lamps and shade, on everything.
    LightReach { of: ship, on: None, chunks: light.chunks(), sky: Some(up_in_ship) },
    // The world's light, on the ship.
    LightReach { of: world, on: Some(ship), chunks: around_ship, sky: None },
]);
```

`set_light_reaches` makes grids light each other. Only chunks that got their light from
`set_chunk_light` take part, so also upload the world's chunks around the ship
(`LightEngine::brick`). There can be 128 entries. Call it when grids appear or their
chunks change, not when they move. This light shows if `VoxelShading::voxel_light` is on.

### Your own vertex format

To store more per vertex, for example a tangent or how much a leaf sways, create the
renderer with `VoxelRenderer::with_vertex_format`. A `VoxelVertexFormat` has a function
that writes each quad as `u32` words, and WGSL that reads them:

<!-- sample: use quasar::render_voxel::VoxelVertexFormat; use quasar::voxel_mesh::Quad; const WGSL: &str = ""; -->
```rust
let format = VoxelVertexFormat::new(14, WGSL, |quad: &Quad, words: &mut Vec<u32>| {
    for p in quad.positions {
        words.extend([p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]);
    }
    words.extend([quad.material, quad.user as u32]);
});
```

The WGSL defines `custom_vertex`; its contract is in the documentation of
[`VoxelVertexFormat`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-voxel/src/lib.rs).
`Quad::user` and `Quad::colors` carry whatever your `ModelSource` put in them. Smooth
terrain keeps the built-in format.

`EncodedLayer::with_user` gives a layer a number that all its quads share, such as an index
into your own list of materials. Shaders read it as `instances[instance].user`. Because it is
the same for a whole draw, the graphics card looks up the material once and not for each
vertex, as it would with a number in the quad's words. To have several numbers in one chunk,
upload its layer in several [variants](#your-own-shaders).

`upload` encodes on the calling thread. To do it on your meshing threads, call
`VoxelVertexFormat::encode_mesh` there and pass the result to `upload_encoded`.

### Submitting on another thread

`upload` and `set_chunk_light` normally hand their data to the queue at once. While
another thread is submitting, the queue is locked and the call waits for it, which can
take milliseconds. If your game records frames on one thread and submits on another,
set `VoxelRendererConfig::staged_uploads`. The uploads then collect until you encode
them, once a frame:

<!-- sample: let (gpu, renderer): (&quasar::frame::Gpu, &mut quasar::render_voxel::VoxelRenderer) = todo!(); let mut commands: Vec<quasar::gal::CommandBuffer> = vec![]; -->
```rust
// After the uploads of this frame, before its voxel passes:
let mut encoder = gpu.encoder("chunk uploads");
renderer.encode_uploads(&mut encoder);
commands.push(encoder.finish());
```

Always submit these commands, and before the passes. If they get lost, the chunks in
them have no geometry until you upload them again. Quasar's own renderer uploads and
submits on one thread, so it doesn't need this.

### Your own shaders

`VoxelPassOptions::programs` replaces the fragment shader of a layer in the normal pass.
For a shader pack that draws terrain several times per frame, `prepare_pass` records a
`VoxelGeometryPass` with its own camera, up to 8 color targets, and a
`VoxelProgram` per layer with blend, depth and cull state. Programs are WGSL, or GLSL and
SPIR-V with the `glsl` and `spirv` features of `quasar-render-voxel`.

Put the textures, samplers and buffers that the programs read into
`VoxelGeometryPass::bindings`, from group 1 on. One list serves every program of the pass, and
each takes what it uses. It is the same `ProgramBindings` that
[records](render-3d-library.md#your-own-shaders) take.

A pass with an `order` or `sequence` is cached under its `label`: while the list, its chunks and the
programs stay the same, the next pass with that label reuses its draws. Chunks outside the list can
come and go meanwhile. When a few of its chunks or steps change, as while a world streams, only
those are worked out again. For that, set `any_order` (see below) on all programs of a pass or on
none, and if you set it, list one layer after another. Give each pass in a frame its own label. With `face_groups`,
a kept pass also leaves out faces that point away from the camera, and works out again only the
steps whose visible sides changed. Both lists are `Arc` slices that the renderer shares instead of
copying. Clone the same `Arc` into the pass while your list stays the same.

The renderer keeps the programs it has drawn with. When your game reloads or switches its shaders,
call `forget_programs` to free the old ones. The chunks stay, and the next pass compiles what it needs.

#### Compile them ahead of time

A pass compiles a program when it first draws with it, for example when the first water comes into
view, and that frame is late. To avoid it, compile the programs on another thread while the game
loads or keeps drawing. No chunk has to exist for it:

<!-- sample: let (gpu, voxels, water, formats): (&quasar_frame::Gpu, &mut quasar_render_voxel::VoxelRenderer, quasar_render_voxel::VoxelGeometryPass, quasar_render_voxel::PassFormats) = todo!(); -->
```rust
let mut build = voxels.pipeline_build(gpu);
build.add_pass(&water, &formats);
let worker = std::thread::spawn(|| build.run());

// In a later frame, when `worker.is_finished()`:
let installed = voxels.install(worker.join().unwrap());
for failure in &installed.failures {
    eprintln!("{} {:?}: {}", failure.label, failure.layer, failure.error);
}
```

Give `add_pass` each pass as you will draw it, with the formats of its render pass. All layers and
variants that have a program are compiled. Textures and buffers that don't exist yet can be
placeholders, as for [records](render-3d-library.md#your-own-shaders). `run` uses all processors
unless you set `with_threads`, and `install` takes next to no time. A pass that draws before that
compiles what it needs itself.

Installed programs stay until you call `forget_programs`. To switch to another set of shaders, call
it just before `install`. `VoxelStats::pipelines_created` tells how many pipelines a pass had to
make. In a steady frame it is 0.

By default a pass culls against its camera and sorts translucent chunks. Set `order` or
`sequence` to control exactly what is drawn and when. `EncodedLayer::with_variant` splits a
layer into more material classes, each with its own program in `variants`. A `DrawStep` draws
one or more variants of a chunk's layer, given as a `VariantSet`. The fields are documented in
[`pass.rs`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-voxel/src/pass.rs).

Set `VoxelProgram::any_order` on the programs of solid and cutout blocks if depth alone
decides what shows. Chunks lie in several geometry pages
(`VoxelRendererConfig::page_bytes`), and in a strict order each change of page takes a call
of its own. With `any_order` the renderer groups the steps of a layer by program and page, which
keeps the number of calls low however long the world streams. Your list then needs only one step
per chunk and layer, near to far, and no sorting by variant:

```rust
use quasar_render_voxel::{ChunkKey, DrawStep, VariantSet, VoxelGeometryPass};
use quasar_voxel::Layer;

/// `visible`: each chunk, nearest first, with the variants the camera can see.
fn draw_solid(pass: &mut VoxelGeometryPass, visible: &[(ChunkKey, VariantSet)]) {
    let steps = visible.iter().map(|&(chunk, variants)| DrawStep {
        chunk,
        layer: Layer::Opaque,
        variants,
    });
    pass.sequence = Some(steps.collect());
}
```

The variants that a chunk uploads together lie next to each other in its geometry page. Those with
neighbouring numbers and equal programs are therefore a single draw, also when each variant holds the
faces of one direction. A variant you leave out splits it in two. `VoxelStats::joined_draws` counts
the draws this saves.

`encode_pass` does the same as `prepare_pass` in a command encoder that your game already
has open, so a pass in the middle of your frame needs no command buffer of its own.

To draw voxels into a render pass that other things share, split it in two: `prepare_draws` does
the uploads before the render pass, and `PreparedDraws::draw` draws inside it. Prepare all the
voxels that the render pass gets before you open it:

```rust
use quasar_frame::GraphicsResult;
use quasar_render_graph::FrameRecorder;
use quasar_render_voxel::{PassFormats, VoxelGeometryPass, VoxelRenderer};

fn draw_world(
    frame: &mut FrameRecorder<'_>,
    voxels: &mut VoxelRenderer,
    solid: &VoxelGeometryPass,
    water: &VoxelGeometryPass,
) -> GraphicsResult<()> {
    let gpu = frame.gpu;
    let formats = PassFormats {
        colors: vec![frame.info().format],
        depth: frame.info().depth.as_ref().map(|depth| depth.texture().format()),
        samples: 1,
    };
    let solid = voxels.prepare_draws(gpu, frame.encoder(), solid, &formats)?;
    let water = voxels.prepare_draws(gpu, frame.encoder(), water, &formats)?;
    if let Some(pass) = frame.pass()? {
        solid.draw(pass);
        // Models can go here, in the same render pass.
        water.draw(pass);
    }
    Ok(())
}
```

If a frame draws voxels in several render passes, such as a shadow map and the camera's, prepare
all of them before the first one. Preparing copies what changed to the graphics card, and copies
between two render passes make it wait. Passes with the same camera and shading share what they
read, so only the first one copies it. `VoxelStats::upload_bytes` is what a pass copied, 0 if
nothing changed. Submit the commands in the order you prepared them. If you drop some, the next pass
copies everything again.

The formats are those of the open render pass, which may also have a stencil or several samples.
The targets in the `VoxelGeometryPass` are not used. Upload and remove chunks before the first
`prepare_draws` or after the last `draw`.

Call `ProgramSource::shared` on programs that you use every frame, so that their source is
hashed only once.

wgpu adds [safety checks](render-graph.md#checks-in-your-programs) to every program. With
`ProgramSource::with_checks` you can leave some out of a program that you trust. A WGSL
program is compiled together with the voxel shader, so without `bounds_checks` your
geometry must name only materials that the renderer has.

wgpu validates every indirect draw, also in release builds. If you draw many thousand
steps per frame, leave `InstanceFlags::VALIDATION_INDIRECT_CALL` out of the flags of
your `InstanceDescriptor`, or start the game with `WGPU_VALIDATION_INDIRECT_CALL=0`.
Wrong arguments from your own shaders then reach the driver unchecked.

#### Leave out what the camera can't see

A chunk of far land can have thousands of quads, and often only a corner of it is in view. Set
`cull` on a pass to leave out the rest:

<!-- sample: let mut pass: quasar_render_voxel::VoxelGeometryPass = todo!(); -->
```rust
use quasar_render_voxel::CullMode;

pass.cull = Some(CullMode::Auto);
```

The quads of each layer are split into clusters, small groups that follow each other. Each has a
box around it and, if all its quads face the same way, a direction. The pass leaves out the
clusters that are outside its view and, in programs that cull back faces, those that face away.
What remains is drawn in the same order, and the picture is the same.

`Auto` does this on the graphics card, in a small compute step before the render pass. Where the
card can't, and with `CullMode::Cpu`, the processor does it. The camera then no longer changes the
pass's list, so a pass with an `order` or `sequence` keeps it while the player looks around.

Quasar makes the clusters for `upload` and `encode_layer`. If you encode the quads yourself, call
`EncodedLayer::split` with the size and the box of each quad, and quads that are close to each
other should also follow each other. 64 to 256 quads for each cluster work well.

Measure whether it pays. In `pass_benchmark`, far land of 324 chunks and 2 million triangles draws
0.6 million of them and costs about 0.1 ms more processor time in each pass. Passes over small
chunks gain little. A chunk becomes at most 8 draws, because each one costs processor time, so a
few clusters between visible ones can still be drawn. Leave `cull` off in a pass whose vertex
program moves the geometry out of the boxes. `VoxelStats::clusters_culled` counts what the
processor left out. What the graphics card leaves out isn't counted.

#### Leave out what is hidden

Where the graphics card culls, a pass can also leave out clusters that are behind something
nearer. Give it the depth that is there already, for example of the near land, as a `DepthPyramid`:

<!-- sample: let mut pass: quasar_render_voxel::VoxelGeometryPass = todo!();
let (gpu, mut encoder, depth): (&quasar_frame::Gpu, quasar::gal::CommandEncoder, quasar::gal::TextureView) = todo!(); -->
```rust
use quasar_frame::DepthPyramid;
use quasar_render_voxel::{CullMode, Occluders};

// Once. `true` if your larger depths are nearer.
let mut pyramid = DepthPyramid::new(gpu, false)?;

// In each frame, after the near land is drawn and before the far land.
pass.cull = Some(CullMode::Auto);
pass.occluders = Some(Occluders {
    depth: pyramid.make(gpu, &mut encoder, &depth)?,
    camera: pass.camera,
});
```

`camera` is the one that the depth was drawn with, over the whole texture. It may have a nearer far
plane than the pass. Clear the depth to its far end, 1 or for reversed depth 0: where it still has
that value nothing was drawn, and nothing is hidden. There are two ways to use it:

- **This frame's depth**, as above. The picture stays the same.
- **The last frame's depth**, with the last frame's camera. Land then hides land of the same pass
  too, so more is left out. But what comes out from behind something shows one frame late, and
  where only a gap thinner than a pixel showed it, it can be missing for a frame. What the last
  frame didn't have in its picture is always drawn.

The texture needs the usage `TEXTURE_BINDING` and one sample. Making the pyramid costs about
20 µs of processor time and one small compute step for each frame, whose cost on the graphics card
grows with the size of the picture. Testing the clusters costs next to nothing. In a test on the
far land above, the pass went from 73 to 13 ms on our software driver when everything beyond 150
units was hidden, and making the pyramid added about 6 ms. Measure on a weak card before you turn it on there.

#### Leave out the backs of see-through quads

The translucent quads of a chunk are in one order, far to near, so they can't be split by direction
as those of solid blocks are. If you set that order yourself, put the quads that face the camera
first and say how many they are:

<!-- sample: let mut pass: quasar_render_voxel::VoxelGeometryPass = todo!();
let mut renderer: quasar_render_voxel::VoxelRenderer = todo!();
let (chunk, order, facing): (quasar_render_voxel::ChunkKey, Vec<u32>, u32) = todo!(); -->
```rust
// Those that face the camera, far to near, and then the others in any order.
renderer.set_translucent_order(chunk, &order)?;
// Variant 0 of the layer.
renderer.set_translucent_facing(chunk, 0, facing)?;

pass.translucent_facing = true;
```

Layers whose program culls back faces then draw only the first ones, and the picture is the same.
Say it again whenever the camera crosses the plane of a quad: a new order forgets the number, and
without one all quads are drawn. Leave `translucent_facing` off in passes from another camera, such as a
shadow map, and don't put the others last if a pass blends both sides of the quads.

It pays where the vertex program is large and there is much glass. On our software driver, a million quads of
which half faced away took about 40% less time for a frame, and preparing the pass took as long as before.
The orders that Quasar sorts itself don't have this.

### Several cameras in one frame

A screen that shows another place, a mirror or a split screen needs a second picture of the same
world. One `VoxelRenderer` draws them all, each with its own camera and size, and in the same
submission. So do the [3D renderers](render-3d-library.md) such as `RecordRenderer`, `PropRenderer`
and `RenderState3D`. Each picture is the same as if its camera were the only one.

Chunks, models and records are uploaded once. What a camera needs of its own is small: in our test a
second camera that moves sends less than 2 KB a frame, and one that stands still no more than it
would alone.

Give each camera its own:

- **Targets**, color and depth. The depth of one must not be cleared while another still needs it.
- **Labels** of passes, such as `"mirror solid"`, so that each keeps its own list of draws.
- **`DepthPyramid`**, if you [leave out what is hidden](#leave-out-what-is-hidden), and the camera
  that its depth was drawn with.
- **Camera for records**: put it in a `block` of the draw's
  [`ProgramBindings`](render-3d-library.md#your-own-shaders). Each draw keeps its own bytes. The
  uniform of a `RecordBatch` has one value for the whole submission.

The quads of see-through blocks are in one order for each chunk, and two cameras usually need
different ones. Each pass sorts them for its camera and sends what changed, so the pictures are right,
but two cameras that see much water sort it again in every frame. Turn `sort_translucent` off for the
smaller picture, in `VoxelPassOptions` or the `VoxelGeometryPass`. It then takes the order of the
camera before it, which can show some see-through quads in front of nearer ones. An order of your
own, from `set_translucent_order`, stays for all cameras until you set another one.

`set_visible_chunks` holds for every later `prepare`. Call it for each camera before you prepare its
picture. A `VoxelGeometryPass` takes the chunks in its own `order` or `sequence` instead.

### Distant terrain

`FarTerrain` draws the ground beyond the loaded chunks as coarse tiles that double in size
with distance:

<!-- sample:
fn height_at(_: i32, _: i32) -> i32 { 0 }
fn is_loaded(_: i32, _: i32) -> bool { false }
let (gpu, mut renderer): (quasar::frame::Gpu, quasar::render_voxel::VoxelRenderer) = todo!();
let camera = [0.0, 0.0]; -->
```rust
use quasar::render_voxel::FarTerrain;
use quasar::voxel::GridId;
use quasar::voxel_view::FarConfig;
use quasar::voxel_mesh::{Column, ColumnSampler};

struct Ground;
impl ColumnSampler for Ground {
    fn sample(&self, x: i32, z: i32, _step: i32) -> Column {
        Column { height: height_at(x, z), top: 0, side: 1 } // `top` and `side` are materials
    }
}

let mut far = FarTerrain::new(&mut renderer, GridId(2), FarConfig::default());
// Each frame, with the camera's x and z and which chunk columns are loaded:
far.update(&gpu, &mut renderer, camera, is_loaded, &Ground)?;
```

It uploads a limited number of tiles per call, nearest first. For overhangs, floating
islands or tree crowns, implement `LayerSampler` and call `update_layered`.
`FarTerrain::facing` turns the terrain to another side, for planets.

A `FarPolicy` for `FarSelector` in `quasar-voxel-view` decides how fine the tiles are and
limits them to an area. Its `update_ready` keeps old tiles until the new ones have loaded.
