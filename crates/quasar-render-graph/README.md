# quasar-render-graph

Combines several renderers into one frame for [Quasar](../../README.md). A
`Composer` runs features in order, such as a 3D world, a shader pack and a HUD.
Each feature reads a snapshot of the frame's data, so the frame can be drawn on
another thread while the game simulates the next one.

```rust
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_render_graph::{Composer, OwnedSnapshot, RawPass};

struct Score(u32);

let gpu = Gpu::headless()?;
let target = OffscreenTarget::new(&gpu, 1280, 720)?;
let mut composer = Composer::new();
composer.add(100, RawPass::new("hud", |ctx| {
    let _score = ctx.snapshot.get::<Score>();
    let encoder = ctx.gpu.encoder("hud");
    // Record passes into `ctx.target`.
    Ok(vec![encoder.finish()])
}));

let mut snapshot = OwnedSnapshot::new(0);
snapshot.insert(Score(3));
let picture = composer.render_offscreen(&gpu, &target, &snapshot.view())?;
```

```toml
quasar-render-graph = { git = "https://github.com/HungLo2020/Quasar" }
```

The `pipeline` module runs shader packs written in JSON and WGSL. The `passes`
module runs full-screen and compute passes with shaders you already have.

| Feature | Adds |
|---|---|
| `runtime` | A plugin for `quasar-runtime` apps |
| `window` | The same, drawing to the app's window |
| `spirv` | SPIR-V shaders in `passes` |
| `pictures` | JPEG, WebP, GIF and BMP images besides PNG |

In the `quasar` crate, use the `render-graph` feature.

Guide: [The renderer](../../docs/render-graph.md)
