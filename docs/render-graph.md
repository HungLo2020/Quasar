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

## Starfall

Starfall renders through the composer: `starfall::render::WorldFeature`
(order 0) and `HudFeature` (order 100) read a `Shown` world and, when a menu
or console is open, a borrowed `Ui`. The headless screenshots
(`--ticks 1200 --screenshot`, `--replay ... --screenshot`) are byte-identical
to the pre-composer renderer, and `tests/render.rs` checks that submit-thread
frames match inline frames pixel for pixel with a measured frame time.
