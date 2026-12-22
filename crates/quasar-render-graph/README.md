# quasar-render-graph

The frame composer: one frame on one GPU device, drawn by ordered
features from any renderer, from one extracted snapshot.

* `RenderSnapshot`: per-frame data extracted from the simulation,
  keyed by type. Features read only the snapshot, never the game state,
  so the next tick can run while the GPU work is recorded.
* `RenderFeature`: one step of the frame (a 3D world pass, a voxel
  terrain pass, a 2D HUD, a raw wgpu pass via `RawPass`). Features run
  in `(order, insertion)` order and return command buffers.
* `Composer`: the ordered features, with a per-feature report of
  command buffers, CPU time and stats.
* `SubmitThread`: an optional thread that owns the GPU, the composer
  and the output and does every GPU call, one frame in flight. The
  composer is built on that thread, so features need not be `Send`.
* `pipeline`: data-defined full-screen pass pipelines (shader packs)
  loaded from JSON and WGSL, run after the features.
* `passes`: full-screen passes with the game's own programs, binding
  numbers and uniform bytes: SPIR-V (feature `spirv`), a naga module or
  WGSL. For shaders that already exist, such as GLSL packs.
* `runtime` (feature): `Extract` systems fill `runtime::Extracted`,
  the `Render` schedule composes it inline or on the submit thread.
* `standard` (feature): `StandardRenderPlugin` draws the scene components
  with shadows, animated models and the on-screen UI, with no game code.
  Games add their own drawing to its steps with `standard::StandardParts`,
  or replace any of them (`examples/own_step.rs`).
* `terrain`, `sky`, `water`, `tilemap`, `liquid`, `particles`, `lights-2d`, `voxel`
  (features): the standard renderer draws these too.

## Using it

```toml
[dependencies]
quasar-render-graph = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `render-graph` feature (`quasar::render_graph`).

Guide: [Frame composer](../../docs/render-graph.md). All crates: [docs/crates.md](../../docs/crates.md).
