# quasar-render-2d

Ordered sprites, quads, bitmap/shaped text, indexed palettes and pixel masking.
GPU rendering uses native wgpu types through VulkanicGAL. CPU drawing and
`reference::rasterize` remain available with `default-features = false`, without
windowing, wgpu or physics. Default GPU features are `gpu` and `native`; backend
features `vulkan`, `metal`, `dx12`, `gles` forward upstream support.

```rust
use quasar_render_2d::{Canvas, Rect, Textures, Renderer2D};
let textures = Textures::default();
let mut canvas = Canvas::new(640, 400)?;
canvas.rect(Rect::new(20., 30., 80., 40.), [92, 230, 204, 255]);
let mut renderer = Renderer2D::headless()?;
let rgba = renderer.render_to_image(&canvas, &textures)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

`Renderer2D::for_window` accepts an owned window Arc, physical size and display
options. `present` uses Quasar's optional native surface helper. Forward resize
events; zero size defers. Fit/integer scaling, aspect correction, letterboxing,
nearest/linear sampling and mouse-to-canvas mapping share `Viewport` math.
`Renderer2D::from_gpu` accepts a caller-created `quasar_frame::Gpu` owner.

For composition, `RenderState2D::new(&gpu)` owns renderer resources only.
`prepare(&gpu, &canvas, &textures, &target, options, LoadOp::Load)` returns a native
single-use `CommandBuffer` plus draw/upload statistics. Use `Clear` for the
canvas clear color. Order 3D, raw native passes and 2D buffers on the same queue;
wgpu derives transitions and lifetimes. The 2D renderer leaves caller depth
unchanged. [Composition](../../examples/composition/README.md) exercises this.

`Canvas::append_canvas` appends recorded quads in order with a translation and
nonnegative axis-aligned scale, a destination clip and texture-ID resolver. It
remaps image and palette IDs, retains pixel states and leaves destination drawing
state intact. It does not draw the source clear color or transfer texture data.
Pixel mask bits remain shared with the destination. Rotation is intentionally
excluded because captured clips are axis-aligned. The composition example embeds
a separate HUD canvas. `line`, `polyline`, `outline_rect`, `circle_outline` and
`bitmap_text_width` offer simple quad-based drawing; line joins may overlap and
circle quality is selected by segment count.

Insert immutable RGBA8 `Image`s in `Textures`, then draw their `TextureId` with
`Sprite`. Source rectangles use texture pixels, destinations world coordinates.
Transforms, camera and captured per-quad clips preserve draw order. Adjacent
compatible quads batch (same texture, palette, pixel state, filter and blend
mode); draws are never reordered.
Images upload once, geometry/uniforms per preparation. `stats()` reports batches,
quads and uploaded bytes. Removing an image invalidates its ID. Native commands
retain resources after owner removal. IDs cannot alias another texture store.

`register_texture(&gpu, &mut textures, &view)` retains an existing sampled native
RGBA8/BGRA8 2D single-layer texture view, without reading files, making a second
device or uploading a copy. The caller owns write ordering. Publish a new ID for
a replacement texture. GPU-only images have dimensions but no CPU pixels, so the
reference renderer rejects them. Native validation checks device/type compatibility.

**Coverage textures.** A glyph atlas or mask needs one byte per pixel, not four.
`Textures::insert_coverage(CoverageImage)` takes such an image, and
`register_coverage_texture` an existing `R8Unorm` view. Both draw as white with
that alpha, so a quad's colour tints them, with every filter, blend mode and
pixel state and in the reference renderer too. The bytes also work as palette
indices, but a coverage texture can't be a palette.

`create_dynamic_texture` returns a stable texture ID. Stage tightly packed RGBA8
with `update_dynamic_texture` or transfer a Vec with its `_owned` variant.
A drawing preparation consumes pending pixels into an immutable GPU generation;
unchanged preparations reuse that generation and upload zero bytes. Native
command buffers retain their own generations, including abandoned/reordered
preparations. Updating creates a new native texture; this favors correctness
under arbitrary submission order over persistent texture allocation. There is no
fixed three-frame exhaustion rule. `destroy_dynamic_texture` removes the ID;
encoded commands remain valid.

`FramebufferPresenter` instead owns a private native image and reuses its texture
and bindings. It encodes each software framebuffer upload before drawing in the
same immediately submitted frame. Geometry and viewport buffers also grow/reuse
native allocations; per-preparation staging copies preserve ordered snapshots.
Explicit readback waits. Standalone presentation defaults to waiting;
`set_frame_overlap(true)` enables polling.

**Drawing inside your own frame.** `RenderState2D::encode` records a canvas into
the caller's `CommandEncoder` instead of returning a command buffer, for a UI in
the middle of a frame the game records itself. It draws after what the encoder
holds and before what follows. Its arguments are those of `prepare_with` plus
the encoder. In a steady frame neither checks textures or looks for pipelines
again: bindings are kept per texture until `Textures` changes.

**Picture fonts.** `PictureFont` draws text in letters from a sheet, each with its
own width, with bold, italic, lines and shadow; it reads BMFont's text files. See
[the guide](../../docs/text.md#picture-fonts).

## GUI drawing

For GUIs that must match a reference pixel by pixel:

- **Corner colours.** `Quad::corners` holds four colours (top-left, top-right,
  bottom-left, bottom-right) multiplied with the quad colour.
  `vertical_gradient`, `gradient_rect` and
  `sprite_with_corners` set them. Quads are drawn as two triangles split along
  the top-left to bottom-right diagonal, on the GPU and in the reference alike.
- **Blend modes per draw.** `Canvas::set_blend` captures a `BlendMode` per quad:
  `Alpha` (default), `Replace`, `Additive`, `Invert` (crosshair and text caret),
  `Multiply`, `Premultiplied` (premultiplied images and layers), `AddOne`
  (`ONE, ONE` glows and particles), `AddSourceColor` (glint overlays),
  `InverseModulate` (vignettes), `InvertAlpha` and `MultiplyAlpha` (the same
  two, weighted by alpha) and `Custom(BlendFactors)` with any colour and alpha
  factors and operation, like a GPU blend state (no wgpu types).
  Each enum variant documents its exact formula; `BlendMode::factors` returns
  them, and the reference renderer evaluates the same table.
- **Masks.** `Canvas::set_mask` draws what follows through a picture's alpha: a
  round minimap, a shaped frame, a soft edge. It lies where the transform puts
  it when it is set, so its content can turn on its own. It works with every
  blend mode; `Replace` and `Custom` see only the changed alpha.
- **Custom passes mid-canvas.** `Canvas::custom_pass(key)` marks a point in the
  draw order with the current clip and transform. `Renderer2D::render_to_image_with`,
  `present_with` and `RenderState2D::prepare_with` call your recorder there with
  a `CustomPassContext`: the command encoder (quads before already recorded, none
  after), the target, `scissor()` for the clip in target pixels and
  `local_to_target()` for the transform. Record native passes with `LoadOp::Load`
  (3D item models, a player preview, a panorama, a blur); the 2D pass resumes
  after, stencil masks included. `append_canvas` carries passes along;
  `reference::rasterize_with_passes` takes a CPU stand-in for tests.
- **Exact nearest sampling.** The fragment shader solves each pixel centre back
  into the quad's axes with the same formula as `reference::rasterize`, then
  takes `floor(texel + 1/512)` clamped to the source rectangle, so atlas
  neighbours never bleed and GPU and reference pick the same texel. At integer
  GUI scales with integer positions every texel is an exact scale-by-N copy; at
  fractional scales a pixel centre exactly on a texel edge takes the texel to the
  right or below. Tested at scales 1, 2, 3, 4, 0.5, 0.75, 1.25, 1.5 and 2.5 with
  zero difference. Linear filtering and interpolated corner colours are within
  2/255 of the reference.
- **Sampler parity.** `Filter::NearestSampled` samples with the GPU's nearest,
  clamp-to-edge sampler at the texture coordinate interpolated from the quad's
  corners, as OpenGL and Vulkan 2D renderers do: normalized coordinates per
  vertex (the corner's texel edge over the texture size, `(x + w) / width`)
  and, when the canvas maps one-to-one onto the target, clip positions
  `pixel * (2 / extent) - 1`. Use it when screens must match such a renderer
  on fractional positions and sizes and on minified quads; at whole-pixel
  positions and integer scales it matches `Nearest`. At an exact texel edge the
  texel picked also depends on the order the quad's vertices reach the GPU, so
  `Canvas::set_quad_vertex_order` takes that renderer's order:
  `QuadVertexOrder::CLOCKWISE` (default, `(TL, TR, BR), (TL, BR, BL)`),
  `COUNTER_CLOCKWISE` (`(TL, BL, BR), (BR, TR, TL)`, corners listed TL, BL, BR,
  TR with indices `0 1 2 2 3 0`) or any order with `QuadVertexOrder::new`
  (both triangles keep the top-left to bottom-right diagonal). The ignored GPU
  test `gpu_nearest_sampled_matches_a_standard_sprite_pipeline` draws
  fractional and minified sprites through both and a hand-written sprite
  pipeline in three orders: zero differing pixels on llvmpipe. The reference
  renderer takes `floor` of the coordinate there, which is close to but not
  bit-exact with a GPU.
- **Scaled UIs.** `Canvas::set_projection(Some([1280.0 / 3.0, 240.0]))` lays a
  canvas out in its own units, fractional extents included, instead of pixels.
  Positions, clips, the camera and custom passes are in units;
  `Canvas::extent` returns the size to lay out in and `CustomPassContext::extent`
  passes it on. Set it before drawing. When the canvas covers its whole target,
  vertices land at `position * (2 / extent) - 1`, as with an orthographic matrix
  of that extent, so nothing is rounded by scaling positions to pixels first.
- **Bilinear parity.** `Filter::LinearSampled` is the linear counterpart of
  `NearestSampled`: the GPU's bilinear sampler at the interpolated coordinate.
  `Linear` solves the coordinate from the pixel centre, which can differ by a
  level on rotated images. The ignored GPU test
  `gpu_projected_canvases_match_a_standard_sprite_pipeline` draws 2,400 quads,
  upright and rotated, at a 341.33 unit extent with both sampled filters: zero
  differing pixels on llvmpipe. The reference renderer draws it like `Linear`.
- **Normalized sources.** `Sprite::source_uv` takes the source rectangle in 0 to
  1 coordinates instead of texels (`source`), as many atlas files have it. The
  sampled filters use it as it is. Going through texels can round it when the
  texture's size is not a power of two, which moves exact texel edges by a pixel.

Batching numbers for an inventory-sized screen (854x480, GUI scale 2: 180 slots
with counts and durability bars, creative tabs, recipe book, a 30-line tooltip,
chat; 3,797 quads over a GUI atlas, an item atlas, a font page and the white
texture), from `gpu_inventory_screen_batching_numbers` (release build):

| Draw order | Batches | Instance bytes | CPU prepare per frame |
|---|---|---|---|
| Each item, then its count | 352 | 364,512 | 0.94 ms |
| Items first, then counts | 173 | 364,512 | 0.76 ms |

Each quad is 96 bytes of instance data; atlases upload once. A batch ends when
the texture, blend mode, pixel state or filter changes, or at a custom pass.
Run `cargo test --release -p quasar-render-2d -- --include-ignored --nocapture
inventory` to get the numbers on your GPU.

`IndexedImage`, `Palette`, `PaletteBinding`, palette cycles and `PixelState`
implement reusable palette swaps/animation and stencil priority/masking. Palette
indices use nearest sampling; changing a palette does not reupload index images.
Both CPU and GPU apply transparent/excluded indices, alpha thresholds, read/write
masks and color-write suppression. `PixelState::discard_zero_alpha` drops only
pixels whose alpha is exactly zero, as a shader's `if (color.a <= 0.0) discard;`
does, where `alpha_min: 1` also drops alpha below half a level. See [retro rendering](../../docs/retro-rendering.md).

Optional `lights` adds the module `lights`: `Lights2D` multiplies a picture with
lamps, sharp shadows, and daylight and light that spread through tiles. In a
canvas, call it in a custom pass between the world and what stays bright;
`CustomPassContext` has the `gpu` and `local_to_clip()` for it. It is what the
components `Lighting2d` and `Light2d` use. Guide:
[Light without components](../../docs/tile-worlds.md#light-without-components).

Optional `text` adds `GpuTextAtlas` and `quasar-text`; bitmap-only applications
compile no font dependencies. Unchanged glyph atlas pages upload zero bytes.
`release_targets` clears stencil caches; `release` clears renderer caches and
marks the state released. Drop the renderer to release pipeline/layout owners.
Prepared buffers remain valid under native resource ownership.

```sh
cargo test -p quasar-render-2d --no-default-features
WGPU_BACKEND=vulkan cargo test -p quasar-render-2d --features text -- --include-ignored --test-threads=1
```
