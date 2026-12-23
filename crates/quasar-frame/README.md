# quasar-frame

GPU setup and frame presentation for [Quasar](../../README.md)'s renderers. It
opens a wgpu device, draws to a window or to an image, and times frames on the
CPU and GPU.

```rust
use quasar_frame::{render_offscreen, Gpu};

let gpu = Gpu::headless()?;
let picture = render_offscreen(&gpu, 640, 360, |gpu, _target| {
    let encoder = gpu.encoder("frame");
    // Record passes into `_target`, or call a renderer's `prepare`.
    Ok(vec![encoder.finish()])
})?;
picture.write_png("frame.png")?;
```

```toml
quasar-frame = { git = "https://github.com/HungLo2020/Quasar", features = ["native", "png"] }
```

For a window, `FrameSurface::for_window` returns the device and the surface.
It recovers when the window is resized, minimized or loses its surface.

| Feature | Adds |
|---|---|
| `native` | All desktop backends: `vulkan`, `metal`, `dx12`, `gles` |
| `png` | `Image::write_png` |

No backend is on by default, so choose at least one.

In the `quasar` crate, use the `frame` feature.

Guides: [The 3D rendering library](../../docs/render-3d-library.md),
[Profiling](../../docs/profiling.md)
