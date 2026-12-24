# quasar-render-standard

The standard renderer of [Quasar](../../README.md). `StandardRenderPlugin`
draws a scene made of components, in 2D and 3D, together with its UI.

```rust
use quasar_components::render::{Camera, Mesh};
use quasar_components::Transform;
use quasar_render_standard::{screenshot, StandardRenderPlugin};
use quasar_runtime::prelude::*;

let mut app = App::new();
app.add_plugins(StandardRenderPlugin::default());
app.world_mut().spawn((Camera::default(), Transform::from_xyz(0.0, 0.0, 5.0)));
app.world_mut().spawn((Mesh::default(), Transform::default()));
app.startup();
let rgba = screenshot(&mut app, (1280, 720))?;
```

```toml
quasar-render-standard = { git = "https://github.com/HungLo2020/Quasar" }
```

Most games turn on the `render` feature of the `quasar` crate instead, which
also opens a window.

| Feature | Draws |
|---|---|
| `sky` | `Sky` and `Atmosphere` |
| `terrain` | `Terrain` and `Foliage` |
| `water` | `Water` |
| `tilemap`, `liquid` | `TileMap`, and liquids in it |
| `particles` | `Particles` |
| `lights-2d` | 2D lighting |
| `voxel` | `VoxelWorld` |
| `pictures` | JPEG, WebP, GIF and BMP images besides PNG |
| `saves` | A thumbnail for each saved game |

Guides: [3D rendering](../../docs/rendering-3d.md) and
[2D rendering](../../docs/rendering-2d.md) for the components,
[The renderer](../../docs/render-graph.md) for adding your own passes
