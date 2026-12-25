# vulkanic-gal

Re-exports [wgpu](https://docs.rs/wgpu) 30.0.1 for [Quasar](../../README.md).
All Quasar crates use wgpu through this crate, so they always agree on its
version. Use it in your own passes to get the same types, instead of adding
wgpu yourself.

```rust
use vulkanic_gal::{Buffer, BufferDescriptor, BufferUsages, Device};

fn instance_buffer(device: &Device) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("instances"),
        size: 64 * 1024,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
```

```toml
vulkanic-gal = { git = "https://github.com/HungLo2020/Quasar" }
```

The features have the same names as in wgpu. `vulkan`, `metal`, `dx12` and
`gles` are on by default; `webgpu`, `webgl`, `spirv`, `glsl`, `naga-ir`,
`counters`, `trace` and `noop` are off.

In the `quasar` crate, use the `gal` feature (`quasar::gal`).

Guide: [The renderer](../../docs/render-graph.md)
