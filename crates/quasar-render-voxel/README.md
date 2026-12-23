# quasar-render-voxel

The voxel renderer of [Quasar](../../README.md). It draws meshes from
[`quasar-voxel-mesh`](../quasar-voxel-mesh/README.md) with the lights and shadow maps of
[`quasar-render-3d`](../quasar-render-3d/README.md): opaque, cutout and sorted
translucent chunks, any number of moving grids, distant terrain, and passes with your own
shaders. Chunks are culled on the GPU where that is supported.

```rust
use quasar_frame::{Gpu, RenderTarget};
use quasar_math::IVec3;
use quasar_render_3d::Lighting;
use quasar_render_voxel::*;
use quasar_voxel::{GridId, GridTransform};
use quasar_voxel_mesh::MeshBuffers;

fn draw(gpu: &Gpu, target: &RenderTarget, camera: &VoxelCamera, mesh: &MeshBuffers) -> Result<(), Box<dyn std::error::Error>> {
    // Once:
    let materials = VoxelMaterials::solid_colors(gpu, &[[120, 120, 120, 255]])?;
    let mut renderer = VoxelRenderer::new(gpu, materials, VoxelRendererConfig::default())?;
    let grid = GridId(1);
    renderer.set_grid(grid, GridTransform::default(), 1.0);
    renderer.upload(gpu, ChunkKey::new(grid, IVec3::ZERO), ChunkPlacement::new(IVec3::ZERO), mesh)?;

    // Each frame:
    let lighting = Lighting { lights: &[], ambient: [0.4; 3], ..Default::default() };
    let (shading, options) = (VoxelShading::default(), VoxelPassOptions::default());
    let prepared = renderer.prepare(gpu, target, camera, lighting, None, &shading, &options)?;
    gpu.queue.submit([prepared.commands]);
    renderer.submitted(gpu, prepared.submission);
    renderer.retire_completed(gpu);
    Ok(())
}
```

```toml
quasar-render-voxel = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | Default | |
|---|---|---|
| `native` | yes | All GPU backends. To pick some, turn it off and use `vulkan`, `gles`, `metal` or `dx12` |
| `glsl`, `spirv` | no | Shaders in these languages for `VoxelGeometryPass` |

Guide: [Voxel library](../../docs/voxel.md)
