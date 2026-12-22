# quasar-render-voxel

wgpu voxel renderer for Quasar's voxel stack.

`VoxelRenderer` draws `quasar-voxel-mesh` output on a caller-owned
VulkanicGAL device and frame:

* Geometry lives in three paged, deferred-free arenas
  (`quasar-voxel-view::PagedArena`): 12-byte packed quads, 20-byte model
  vertices and 16-byte smooth vertices with their indices. Vertex shaders
  pull from storage buffers; there are no vertex buffers. Quads are indexed,
  so each corner is computed once.
* Per-chunk instances reference a per-grid table of camera-relative
  transforms (computed in `f64`), so worlds far from the origin render
  without jitter and moving grids only update one matrix.
* Opaque and cutout draws are culled on the GPU by a compute pass that
  writes indirect arguments for `multi_draw_indirect` when the device
  supports `INDIRECT_FIRST_INSTANCE`; otherwise (or with
  `CullMode::Cpu`) the CPU culls and issues direct draws.
* A game can replace the quad format with its own
  (`VoxelRenderer::with_vertex_format`, `VoxelVertexFormat`): it
  encodes each quad into its own words and supplies the WGSL that decodes
  them, and can pass extra data to fragment programs.
  A game whose meshing workers already wrote the words uploads them as
  they are (`VoxelRenderer::upload_encoded`, `EncodedLayer`).
* Any number of grids, each moved by one matrix (`set_grid`) and with a look
  of its own if it needs one (`set_grid_look`).
* Optionally (`VoxelRendererConfig::face_groups`) opaque and cutout quads
  are uploaded in face-direction groups, and
  each pass skips, per chunk, the groups that cannot face its camera
  (`VoxelPassOptions::face_groups`).
* Shader packs record their own geometry passes
  (`VoxelRenderer::prepare_pass`, `VoxelGeometryPass`): a WGSL vertex hook
  and fragment program per layer (or full GLSL/SPIR-V stages with the
  `glsl`/`spirv` features), per-program blend, alpha cutoff, depth and cull
  state, the pack's bind groups, its own camera and targets, and the game's
  draw order. Layers can be split further into variants with their own
  programs (`EncodedLayer::with_variant`, `LayerVariant`), drawn in any
  sequence of chunk, layer and variant (`DrawStep`). Neighbouring draws
  that share a program and a page go out as one multi-draw, in that order.
* Translucent chunks draw back to front and re-sort their quads when the
  camera crosses a quad plane.
* Light per cell that changes without new geometry
  (`VoxelRenderer::set_chunk_light`), and grids that light and shade each
  other where they are (`set_light_reaches`), such as ships in a world. Game
  programs see it with `surface_light`, on every grid alike.
* Lighting and shadows use render-3d's shared `quasar_render_3d::LIGHTING_WGSL`
  module, so voxels and meshes light identically. Voxels can also cast into
  render-3d shadow maps through `VoxelRenderer::prepare_depth`.
* `FarTerrain` fills the ground beyond the loaded area with heightfield
  LOD tiles on their own grid.

## Using it

```toml
[dependencies]
quasar-render-voxel = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. The default `native` feature turns on every
wgpu backend; a game that ships fewer takes `default-features = false` plus its own
(`vulkan`, `gles`, `metal`, `dx12`), and the choice holds through `quasar-render-3d`.
Through the `quasar` umbrella crate it is the `render-voxel` feature (`quasar::render_voxel`).

Guide: [Voxels](../../docs/voxel.md). All crates: [docs/crates.md](../../docs/crates.md).
