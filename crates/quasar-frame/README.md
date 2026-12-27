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

`TextureDesc` and `StagingBatch` create textures in any format and change parts of
them, `MipMaker` makes their mip levels, `DepthCopier` copies depth, and
`DepthPyramid` finds out what is hidden behind it.
`DiffBuffer` takes all of a buffer's contents every frame and uploads what changed.
`ProgramBindings` lists the textures and buffers for a shader of your own, for the
renderers that run one.

| Feature | Adds |
|---|---|
| `native` | All desktop backends: `vulkan`, `metal`, `dx12`, `gles` |
| `png` | `Image::write_png` |
| `noop` | `Gpu::without_card` and `without_card_with`, for tests on computers without a graphics card |
| `spirv` | `parse_spirv`, for renderers that take SPIR-V |

No backend is on by default, so choose at least one.

In the `quasar` crate, use the `frame` feature.

Guides: [The 3D rendering library](../../docs/render-3d-library.md),
[Textures of your own](../../docs/render-graph.md#textures-of-your-own),
[Profiling](../../docs/profiling.md)
