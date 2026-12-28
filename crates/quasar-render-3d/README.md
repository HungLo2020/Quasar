# quasar-render-3d

The 3D renderer of [Quasar](../../README.md), usable without the ECS. It draws
lit meshes with shadows, normal maps, glTF models, skinned characters, fog,
bloom, decals, outlines, GPU particles, terrain, sky and water. A `MeshScene`
keeps a hundred thousand things on the graphics card.

```rust
use quasar_frame::{render_offscreen, rgba8_texture, Gpu};
use quasar_math::{look_at, perspective, Mat4, Vec3};
use quasar_render_3d::*;

let gpu = Gpu::headless()?;
let cube = MeshData::cube().upload(&gpu)?;
let (_texture, white) = rgba8_texture(&gpu, "white", 1, 1, &[255; 4])?;
let mut renderer = SurfaceRenderState3D::new(&gpu, 32, 0)?;

let eye = Vec3::new(2.0, 2.0, 4.0);
let view_projection = perspective(1.0, 16.0 / 9.0, 0.1, 100.0).unwrap()
    * look_at(eye, Vec3::ZERO, Vec3::Y).unwrap();
let camera = LitCamera3D { view_projection, position: eye.to_array() };
let sun = Light::Directional { direction: [-0.5, -1.0, -0.3], color: [1.0; 3], intensity: 1.0 };

let picture = render_offscreen(&gpu, 1280, 720, |gpu, target| {
    let draws = [SurfaceDraw3D {
        mesh: &cube,
        model: Mat4::IDENTITY,
        material: LitMaterial::textured(&white).into(),
    }];
    let lighting = Lighting {
        ambient: [0.2; 3],
        lights: &[sun],
        output_color_space: ColorSpace::Srgb,
        ..Lighting::default()
    };
    let prepared = renderer.prepare(gpu, target, camera, lighting, &draws, None, PassOptions::default())?;
    Ok(vec![prepared.commands])
})?;
```

```toml
quasar-render-3d = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | Adds |
|---|---|
| `native` (default) | All desktop backends: `vulkan`, `metal`, `dx12`, `gles` |
| `model-assets` | Uploading models loaded by `quasar-assets` |
| `visibility` | Frustum culling |
| `terrain` | Terrain rendering |
| `glsl`, `spirv` | Your own shaders in those formats |
| `config`, `diagnostics` | Settings from `quasar-config`, tracing with `quasar-diagnostics` |

In the `quasar` crate, use the `render-3d` feature. To draw components, use
`render`.

Guide: [The 3D rendering library](../../docs/render-3d-library.md)
