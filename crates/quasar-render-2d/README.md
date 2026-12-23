# quasar-render-2d

A 2D renderer for [Quasar](../../README.md): sprites, shapes, text, masks, palettes and
2D light on a canvas. It draws to a window, to an image, or into the same frame as
a 3D renderer.

```rust
use quasar_render_2d::{Canvas, Rect, Renderer2D, Textures};

let mut canvas = Canvas::new(320, 180)?;
canvas.rect(Rect::new(10.0, 10.0, 80.0, 40.0), [64, 160, 255, 255]);
canvas.text([12.0, 60.0], "HELLO QUASAR", 1.0, [255; 4]);

let mut renderer = Renderer2D::headless()?;
let pixels = renderer.render_to_image(&canvas, &Textures::default())?; // RGBA
```

```toml
quasar-render-2d = { git = "https://github.com/HungLo2020/Quasar" }
```

In the `quasar` crate it is the feature `render-2d`. Games made with components use
the feature `render` and the `Sprite` component instead.

| Feature | Adds |
|---|---|
| `gpu` (default) | `Renderer2D`, `RenderState2D` and `FramebufferPresenter`. Without it, `reference::rasterize` draws on the CPU |
| `native` (default) | All graphics APIs of the platform. Choose single ones with `vulkan`, `metal`, `dx12` and `gles` |
| `png` | Reading and writing PNG files |
| `pictures` | Reading JPEG and the other formats of `quasar-pictures` |
| `assets` | Loading images through `quasar-assets` |
| `text` | Drawing text from `quasar-text` |
| `lights` | 2D light and shadows |

Example: `cargo run -p quasar-render-2d --example framebuffer`

Guides: [2D scenes](../../docs/rendering-2d.md), [Text](../../docs/text.md),
[2D light](../../docs/tile-worlds.md)
