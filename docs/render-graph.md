# Frame composer (`quasar-render-graph`)

`quasar-render-graph` draws one frame on one GPU device from ordered
*features* supplied by any renderer: a `quasar-render-3d` world pass, a
voxel terrain pass, a `quasar-render-2d` HUD, or a raw wgpu pass. Every
feature reads one *snapshot* of the frame's data and never the live game
state, so the simulation can run the next tick while the GPU work for this
one is recorded.

It is optional. Games that call `quasar-render-2d`/`3d` directly keep
working; the composer only orders what they already do.

## Pieces

| Type | What it does |
|---|---|
| `RenderSnapshot<'a>` | Per-frame values keyed by type. Values are owned (`insert`, must be `Send + Sync`) or borrowed (`borrow`, inline frames only). |
| `OwnedSnapshot` | A snapshot with only owned values; it can be sent to the submit thread. `view()` gives a `RenderSnapshot`. |
| `RenderFeature` | `name`, `prepare(&FeatureContext) -> FeatureOutput` (command buffers plus draw and upload counts), `resize`, `release`. |
| `RawPass` | A feature from a closure, for one-off wgpu passes. |
| `Composer` | Features in `(order, insertion)` order. `compose` returns the command buffers in that order; `last_report` names each feature with its buffer count, CPU time and stats. Features can be enabled, disabled and reordered by name, and found by type with `feature::<T>()`. |
| `SubmitThread` | A thread that owns the `Gpu`, the composer and the output (offscreen target or window surface) and does every GPU call. One frame waits while another is recorded, so the simulation is at most one frame ahead. `spawn` builds the composer on the thread, so features need not be `Send` (text engines behind `Rc` are fine). `edit` runs a closure on the composer between frames. |

## Runtime integration (`runtime` feature)

`RenderGraphPlugin` adds `Extracted`, `RenderRequests` and `LastFrame`.
Systems in the `Extract` schedule insert values into `ResMut<Extracted>`;
`render_frame` in `Render` takes the snapshot and composes it, inline or on
the submit thread, through the non-send `Renderer` resource. `RenderDevice`
gives any system the wgpu device and queue for creating GPU resources.

```rust
app.add_plugins(RenderGraphPlugin).add_systems(Extract, extract_world);
let renderer = Renderer::threaded(SubmitThread::spawn(gpu, Output::Offscreen(target), |gpu| {
    let mut composer = Composer::new();
    composer.add(0, WorldFeature::new(gpu)?).add(100, HudFeature::new(gpu)?);
    Ok(composer)
})?);
app.world_mut().insert_non_send(renderer);
```

## Shader packs (data-defined pipelines)

`quasar_render_graph::pipeline` loads a pipeline from JSON plus WGSL files,
so a game can change its look, or load a player's shader pack, without
forking a renderer:

```json
{
  "format": 1, "name": "dusk",
  "targets": [{ "name": "lit", "format": "rgba16float", "scale": 1.0 },
              { "name": "bloom", "format": "rgba16float", "scale": 0.5 }],
  "buffers": [{ "name": "look", "values": [0.55, 0.42, 0.62, 0.005] }],
  "passes": [
    { "name": "composite", "inputs": ["scene", "depth"], "buffers": ["look"], "output": "lit", "shader": { "path": "composite.wgsl" } },
    { "name": "blur", "inputs": ["lit"], "output": "bloom", "shader": { "path": "blur.wgsl" } },
    { "name": "final", "inputs": ["lit", "bloom"], "output": "output", "shader": { "path": "final.wgsl" } }
  ]
}
```

- The game draws into `DataPipeline::scene_target` (colour plus a
  sampleable `Depth32Float`); `run` executes the passes in order and the
  last writes the frame (`output`). Targets are `rgba8unorm`, `rgba16float`
  or `r32float`, scaled from the frame size.
- Each pass is a full-screen fragment shader `fs(in: QuasarVertex)`. Quasar
  declares its inputs by name (`scene`, `depth` as `texture_depth_2d`, or an
  earlier target), its buffers (`look.v[0]`, `vec4` arrays), the sampler
  `quasar_sampler`, the per-frame `quasar` uniform (`PostInputs`: resolution,
  time, frame, inverse view-projection, camera, sun) and
  `quasar_world(uv, depth)`.
- `validate` rejects unknown names, reads of later targets, and pipelines
  whose last pass does not write `output`; shader errors are returned, not
  panics. `set_buffer` changes parameters at run time.
- With the composer, `Composer::set_post(Some(Box::new(pipeline)))` draws
  every feature into the scene target and runs the pipeline last; snapshot a
  `PostInputs` to feed it.
- `"shadow": { "size": 2048, "extent": 64.0, "depth": 192.0 }` gives the
  pipeline a sun shadow map: an orthographic `Depth32Float` map centred on
  the camera along `PostInputs::sun_direction`, snapped to whole texels so
  it does not shimmer. After setting `post_inputs`, the game calls
  `shadow_map(gpu)` and draws its casters into `view` with the returned
  world `view_projection` (Quasar's voxel renderer: `prepare_depth`).
  Passes list `shadow` as an input and call
  `quasar_shadow(position, bias)` (3x3 PCF, camera-relative positions
  from `quasar_world`).
- `"gbuffers": [{ "name": "normal", "format": "rgba16float" }]` adds scene
  attachments the renderer writes beside colour; passes read them by name.
  `gbuffer(name)` returns the view to write. The voxel renderer writes the
  `normal` convention (world normal in `rgb`, 1 in `a` on geometry) when
  `VoxelPassOptions::gbuffer` is set. Composer features see only colour and
  depth, so G-buffers are for renderers that know the pipeline.

Voxel Blocks ships the `dusk` pack (`assets/pipelines/dusk`: dusk sky from
depth, distance haze, half-resolution bloom, grade, vignette); run it with
`--pipeline examples/voxel-blocks/assets/pipelines/dusk/pipeline.json`.
The `sunlit` pack (`assets/pipelines/sunlit`) adds sun shadows over near
and far terrain from its shadow map, lit by the normal G-buffer.
`tests/render.rs` checks both packs against golden images, and far (LOD)
terrain on its own.

## Starfall

Starfall renders through the composer: `starfall::render::WorldFeature`
(order 0) and `HudFeature` (order 100) read a `Shown` world and, when a menu
or console is open, a borrowed `Ui`. The headless screenshots
(`--ticks 1200 --screenshot`, `--replay ... --screenshot`) are byte-identical
to the pre-composer renderer, and `tests/render.rs` checks that submit-thread
frames match inline frames pixel for pixel with a measured frame time.
