# quasar-voxel-view

Renderer-neutral planning for voxel worlds: what is visible, what to
stream, which LOD to show, and where geometry lives on the GPU.

* `visibility`: per-chunk face connectivity and a policy-driven
  traversal (cave culling; exit rules, entry accumulation and seeds are
  policy hooks, with a per-chunk game payload passed to the hooks and
  returned with each visit) with frustum and range tests, over chunk
  nodes linked to their face neighbours (about 0.5 ms for 11,000 visible
  chunks; `examples/traversal_benchmark.rs` compares it with a hand-written
  slot-linked traversal: 1.0x to 1.15x its time, and
  `examples/streaming_walk_benchmark.rs` looks for long steps while chunks
  stream).
* `streaming`: ordered load/unload plans around viewers with budgets.
* `far`: level-of-detail tiles that double in size per level, covering the
  ground beyond the loaded area without overlap or holes, with pluggable
  detail policies, an admit hook that limits tiles to any area, ready-gated
  swaps and a root ring with hysteresis.
* `lod`: octree/clipmap node selection with hysteresis and seam flags,
  density sampling and majority downsampling for coarse levels.
* `residency`: best-fit range allocation with deferred frees and pages.
* `draw`: per-chunk draw records and wgpu-layout indirect commands.

Nothing here creates GPU objects; `quasar-render-voxel` (or a game's own
renderer) does the uploads and draws.

## Using it

```toml
[dependencies]
quasar-voxel-view = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `voxel-view` feature (`quasar::voxel_view`).

Guide: [Voxels](../../docs/voxel.md). All crates: [docs/crates.md](../../docs/crates.md).
