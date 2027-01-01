# 2D scenes

A 2D scene is made of sprites and tile maps, seen through an orthographic
camera. You describe them with components, in code or in a scene file. The
[second half](#without-components) of this page covers `quasar-render-2d`, which
draws shapes, pictures and text from code with or without the ECS.

This page is about sprites and cameras. Related pages:

- [Tile worlds](tile-worlds.md): maps, 2D light and liquids
- [Game UI](game-ui.md): menus and HUDs
- [Physics](physics.md): colliders for sprites, with `PhysicsPlugin::two_d()`

## Setup

Turn on the feature `render` in `quasar`, then set the asset folder and add the
standard renderer, in this order:

```rust
app.insert_resource(AssetRoot::folder("assets"));
app.add_plugins(StandardRenderPlugin::default());
```

A camera with an orthographic projection shows the X and Y plane. `height` is
the number of world units from the top of the view to the bottom:

```rust
commands.spawn((
    Camera::orthographic(12.0),
    Transform::from_xyz(0.0, 0.0, 100.0),
));
commands.spawn((
    Sprite { image: "sprites/ship.png".into(), size: [2.0, 1.0], ..Default::default() },
    Transform::from_xyz(3.0, 1.0, 0.0),
));
```

The camera looks along negative Z and sees what is up to 1,000 units in front of
it, so at Z 100 it covers everything a flat scene needs. Its `clear_color` is
the background.

The same scene in a file:

```json
{ "id": "camera", "components": {
    "Transform": { "translation": [0, 0, 100] },
    "Camera": { "projection": { "kind": "orthographic", "height": 12 } } } },
{ "id": "ship", "components": {
    "Transform": { "translation": [3, 1, 0] },
    "Sprite": { "image": "sprites/ship.png", "size": [2, 1] } } }
```

## Sprites

| Field | Default | Meaning |
|---|---|---|
| `image` | none | A picture or a sprite sheet in the asset folder. Without one, the sprite is a plain rectangle |
| `size` | `[1, 1]` | Width and height in world units |
| `area` | whole picture | The part of the picture to show: left, top, width and height in pixels |
| `frame` | 0 | The frame of a sprite sheet to show |
| `tint` | white | Multiplied with the picture's color |
| `layer` | 0 | Sprites on higher layers are drawn in front |
| `smooth` | true | Set to false for pixel art, so that enlarged pixels stay sharp |
| `flip_x`, `flip_y` | false | Mirror the picture |
| `glow` | 0 | How visible the sprite stays in the dark, in scenes with [2D light](tile-worlds.md#light-and-darkness) |

Within a layer, sprites closer to the camera are drawn in front, so you can also
order them with Z. Neighbors in that order with the same picture, tint and
`smooth` share a draw call. A few large sheets are therefore faster than many
small files.

PNG always works. For other formats, turn on `jpeg`, `webp`, `gif` or `bmp`.

## Sprite sheets

A sprite sheet is a picture with many frames, plus a `.sprites.json` file that
says how to cut it up and which frames make each animation clip:

```json
{
  "image": "sprites/hero.png",
  "frame": [16, 24],
  "clips": {
    "idle": { "frames": [0, 1], "fps": 3 },
    "run": { "frames": [4, 5, 6, 7], "events": { "1": "step", "3": "step" } }
  }
}
```

`image` is a path in the asset folder. Frames are numbered from 0 at the top
left, row by row. Use the sheet's file name as a sprite's `image`, and add an
`Animation` to play a clip:

```json
"Sprite": { "image": "sprites/hero.sprites.json", "smooth": false },
"Animation": { "clip": "idle" }
```

Change clips from a system:

```rust
fn animate(mut heroes: Query<(&CharacterState, &mut Animation)>) {
    for (state, mut animation) in &mut heroes {
        let moving = state.velocity.x.abs() > 0.1;
        animation.play(if moving { "run" } else { "idle" });
    }
}
```

`play_once` plays a clip without looping, and `AnimationState::finished()` tells
you when it is over. An [`Animator`](animation.md) can choose clips by rules
instead. Sprites change clips at once; the `fade` field only affects models.

Other fields of a sheet:

- `margin` and `spacing`: pixels around the sheet and between frames.
- `columns` and `count`: how many frames there are. By default, as many as fit.
- `areas`: a list of `[left, top, width, height]` for frames of different sizes.
  It replaces the grid.
- `times` in a clip: seconds for each frame, instead of `fps`. The last number
  also applies to the frames after it.

To build a sheet visually, use the [editor](editor.md). Sheets and pictures
that change while the game runs are reloaded.

### One sheet from many pictures

Many small pictures draw faster if they share one texture. This example packs
pictures of any sizes into one, and writes the sheet file with their `areas`:

```sh
cargo run -p quasar-pictures --example sheet -- assets/icons.png apple.png sword.png chest.png
```

Frame 1 of `icons.sprites.json` is then the sword. To do the same in your own code,
ask `pack` (feature `pictures`) for the places:

```rust
use quasar::pictures::{PackOptions, pack};

let sizes = [(16, 16), (48, 20), (8, 32)];
let options = PackOptions { padding: 1, ..Default::default() };
let sheet = pack(&sizes, &options)?;
println!("a texture of {:?}", sheet.size);
for (size, place) in sizes.iter().zip(&sheet.places) {
    println!("{size:?} at {place:?}");
}
```

It only says where each one goes. Copying the pixels is up to you, and the example
shows how.

- `padding` is free space around each picture. Repeat the picture's edge there, or
  smooth drawing mixes it with its neighbors.
- `align` makes places multiples of a number. With `1 << n`, pictures stay apart in
  the first `n` mip levels.
- `max` is the most that the texture may be wide and high, 8192 by default.
- If something has no place, you get a `PackError` with the numbers of those pictures,
  and never a sheet without them.
- The same sizes and options give the same places every time.

If pictures arrive while the game runs, use a `Packer`. It has a fixed size, each
`insert` takes the next free place, and what has a place keeps it. When it answers
`None`, start a second one. Glyphs are packed this way too.

### Events in a clip

`events` maps a position in `frames`, counted from 0, to a name. When the clip
gets there, the entity sends an `AnimationEvent`, which is the right moment for
a footstep or a sword hit:

```rust
fn footsteps(mut events: MessageReader<AnimationEvent>) {
    for event in events.read().filter(|e| e.event == "step") {
        println!("{} took a step", event.entity);
    }
}
```

Clips advance in fixed ticks, so a server without a renderer gets the same
events. It needs the feature `sprites` and `SpritePlugin`.

## Following the player

Make the camera a child of the player and add `FollowCamera`. It then follows
smoothly instead of moving rigidly with its parent:

```json
{ "id": "camera", "parent": "player", "components": {
    "Transform": { "translation": [0, 0, 100] },
    "Camera": { "projection": { "kind": "orthographic", "height": 12 } },
    "FollowCamera": { "room": [1.5, 1], "offset": [0, 1.5] } } }
```

| Field | Default | Meaning |
|---|---|---|
| `speed` | 6 | How quickly the camera catches up. 0 locks it to the player |
| `room` | `[0, 0]` | How far the player can move from the center, sideways and up or down, before the camera follows |
| `offset` | `[0, 0]` | Where the center of the view is, relative to the player |
| `inside_maps` | true | Never show what is outside the level's tile maps. Maps with a `Collider` count, or all maps if none has one |
| `open_sky` | true | Allow the space above the maps to be seen. Turn it off for caves and top-down maps |
| `area` | none | Left, bottom, width and height of what the camera may show, instead of the maps |

If the view is larger than the allowed area, the camera centers on it. When you
teleport the player with `Motion::jump`, the camera jumps along.

## Without components

`quasar-render-2d` draws to a window, to an image, or into the same frame as a 3D
renderer. Use it for games that draw everything themselves, for tools, and for
custom drawing in a component-based game. In `quasar` it is the feature
`render-2d`, available as `quasar::render_2d`.

Drawing goes to a `Canvas` with a fixed size in its own units, with the origin at
the top left. The renderer scales it to the window:

```rust
use quasar_render_2d::{Canvas, Image, Rect, Renderer2D, Sprite, Textures};

let mut textures = Textures::default();
let ship = textures.insert(Image::load_png("assets/ship.png")?);

let mut canvas = Canvas::new(320, 180)?;
canvas.rect(Rect::new(0.0, 0.0, 320.0, 180.0), [16, 20, 40, 255]);
canvas.sprite(Sprite::new(ship, Rect::new(144.0, 74.0, 32.0, 32.0)));
canvas.text([8.0, 8.0], "SCORE 1200", 1.0, [255; 4]);

let mut renderer = Renderer2D::headless()?;
let pixels = renderer.render_to_image(&canvas, &textures)?; // RGBA, 320 x 180
```

`Image::load_png` needs the feature `png` of `quasar-render-2d`. Through `quasar`,
turn on `jpeg`, which includes it.

`Image::load_png` and `Image::decode_png` refuse a file with a wrong checksum, because it
is probably damaged. They also refuse pictures over 64 MiB in memory, which is 4096 x 4096.
Files from players, such as texture packs, may need more than that. `Image::decode_png_with`
takes `PngOptions`:

| Option | Effect |
|---|---|
| `ignore_checksums` | Opens files with wrong checksums, which some programs always write. If a file really is damaged, the picture may have wrong pixels |
| `max_bytes` | The largest picture in memory, at 4 bytes a pixel. No side can be over 16384 |

An animated PNG loads as its still picture.

To cut a picture up or change it, take its pixels with `Image::into_rgba`. They are not
copied, unless there is a clone of the image.

`write_png` saves RGBA pixels as a file, and `encode_png` returns the bytes of that file
instead, to send them or store them elsewhere.

For a window, create the renderer with `Renderer2D::for_window(window, size,
options)`, call `present(&canvas, &textures)` every frame and `resize` when the
window changes size. `present` returns `PresentOutcome::Deferred` when nothing
could be shown, for example because the window is minimized. The
[app runner](app-runner.md) gives you the window and the loop.

`DisplayOptions` decides how the canvas fills the window:

- `aspect` adds black bars to keep a ratio, such as `Some((16, 9))`.
- `scaling` is `Scaling::Fit`, or `Scaling::Integer` for whole multiples of the
  canvas size. A window smaller than the canvas uses `Fit`.
- `filter` is `Filter::Nearest` for sharp pixels or `Filter::Linear`.

`renderer.viewport(&canvas)` converts mouse positions to canvas positions.

### What a canvas can draw

Everything is drawn in the order you add it. Neighboring draws with the same
texture and blend mode are batched, so group them where the order allows. A
canvas holds up to 65,536 quads.

| To draw | Use |
|---|---|
| Shapes | `rect`, `outline_rect`, `line`, `polyline`, `circle_outline`, `gradient_rect`, `vertical_gradient` |
| Pictures | `sprite`, `sprite_flipped`, `sprite_transformed` for quarter turns, `sprite_with_corners` for any quad |
| Text | `text` with a built-in 5x7 font of capitals, digits and some symbols. For more, see [Text](text.md) |
| Another canvas | `append_canvas` |

A `Sprite` has a `source` rectangle in pixels, a `tint` and its own `filter`.
`SpriteAtlas::grid` cuts a sheet into frames, and `AnimationClip` gives the frame
for a time in milliseconds:

```rust
use quasar_render_2d::{AnimationClip, AnimationFrame, Canvas, Image, Rect, SpriteAtlas, Textures};

let mut textures = Textures::default();
let mut canvas = Canvas::new(320, 180)?;
let sheet = textures.insert(Image::new(64, 24, vec![255; 64 * 24 * 4])?);
let atlas = SpriteAtlas::grid(sheet, [64, 24], [16, 24], 0, 0)?;
let run = AnimationClip::new(vec![
    AnimationFrame { frame: 2, duration_ms: 100 },
    AnimationFrame { frame: 3, duration_ms: 100 },
])?;
canvas.sprite(atlas.sprite(run.frame_at(250), Rect::new(20.0, 20.0, 16.0, 24.0))?);
```

These settings apply to everything drawn after them:

- `set_camera(Camera2D { center, zoom, rotation })`: scroll, zoom and turn the
  world. Set the default camera again before drawing the HUD.
- `set_transform(Transform2D)`: move, scale and rotate a group of draws.
- `set_clip`: draw only inside a rectangle.
- `set_blend(BlendMode)`: `Alpha` (default), `Additive` for glows, `Multiply`,
  `Invert`, `Replace` and more, including `Custom`.
- `set_mask(Some(Mask { texture, destination, source }))`: show draws through the
  alpha of a picture, for a round minimap for example.

`quasar_render_2d::lights` adds [2D light with
shadows](tile-worlds.md#light-without-components) to a canvas.

### Palettes

A retro game can store pictures as color indices and choose the colors while
drawing. Changing the palette recolors everything that uses it:

```rust
use quasar_render_2d::{
    Canvas, Color, IndexedImage, Palette, PaletteBinding, Rect, Sprite, Textures,
};

let mut textures = Textures::default();
let mut canvas = Canvas::new(16, 16)?;

// Four pixels that use colors 0 to 3.
let picture = IndexedImage::new(2, 2, vec![0, 1, 2, 3])?;
let picture = textures.insert(picture.image().clone());
let colors = vec![
    Color([0; 4]),
    Color([255, 0, 0, 255]),
    Color([0, 80, 255, 255]),
    Color([0, 160, 255, 255]),
];
let palette = textures.insert(Palette::new(colors)?.image());

canvas.set_palette(Some(PaletteBinding { texture: palette, transparent_index: Some(0) }));
canvas.sprite(Sprite::new(picture, Rect::new(0.0, 0.0, 16.0, 16.0)));
canvas.set_palette(None);
```

A palette has 1 to 256 colors. `Palette::cycled(range, steps)` returns a copy with
part of the colors rotated, for flowing water and similar effects.

### Per-pixel masks

Each pixel has 8 bits that a draw can test and write, set with
`Canvas::set_pixel_state`. Use them for cutouts, windows, or sprites that go
behind parts of the background. Draws can also skip pixels by alpha or by color
index. See
[`PixelState`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-2d/src/pixel.rs).

### Showing a framebuffer

An emulator, or a game with its own software renderer, already has the finished
pixels. `FramebufferPresenter` scales them to the window:

<!-- sample: use quasar_render_2d::DisplayOptions; let (window, pixels): (quasar::window::GameWindow, Vec<u8>) = todo!(); -->
```rust
use quasar_render_2d::FramebufferPresenter;

let options = DisplayOptions::default();
let mut screen =
    FramebufferPresenter::new(window.shared_native(), (1280, 960), (320, 240), options)?;
// Every frame, with 320 x 240 RGBA pixels:
screen.present(&pixels)?;
```

Run `cargo run -p quasar-render-2d --example framebuffer` for a complete program.

### Sharing a frame with 3D

`Renderer2D` owns its GPU device and window. To draw a canvas over a 3D scene, use
`RenderState2D` with the device you already have:

<!-- sample: use quasar_render_2d::{Gpu, RenderState2D, Canvas, Textures, DisplayOptions};
let (gpu, state, canvas, textures, target, options): (&Gpu, &mut RenderState2D, &Canvas, &Textures, &quasar::frame::RenderTarget, DisplayOptions) = todo!();
let mut command_buffers = vec![]; -->
```rust
use quasar_render_2d::LoadOp;

// Once: let mut state = RenderState2D::new(&gpu)?;
let overlay = state.prepare(gpu, canvas, textures, target, options, LoadOp::Load)?;
command_buffers.push(overlay.commands); // submit after the 3D scene's
```

`LoadOp::Load` keeps the picture that is already in the target. `encode` records
into a command encoder of yours instead. `register_texture` makes a texture
that you rendered yourself usable in a sprite, for a 3D model in a menu or a
minimap. Run `cargo run -p quasar-render-3d --example with_2d` for a complete
program.

A HUD often stays the same for many frames. `prepare_canvas` puts it on the graphics card
once, and `draw` then only binds and draws it, in a render pass that is already open:

<!-- sample: use quasar_render_2d::{Gpu, RenderState2D, Canvas, Textures, DisplayOptions}; use quasar::gal;
let (gpu, state, canvas, textures, target, options): (&Gpu, &mut RenderState2D, &Canvas, &Textures, &quasar::frame::RenderTarget, DisplayOptions) = todo!();
let (hud_changed, encoder, mut pass): (bool, &mut gal::CommandEncoder, gal::RenderPass<'_>) = todo!(); -->
```rust
use quasar::frame::StagingBatch;
use quasar_render_2d::CanvasTarget;

// Once, and again when the size of the window changes:
let mut kind = CanvasTarget::new(target.format, target.size());
// If the pass has a depth attachment:
kind.depth = target.depth.as_ref().map(|depth| depth.texture().format());
let mut hud = state.prepare_canvas(gpu, canvas, textures, kind, options)?;

// Every frame, before the pass:
if hud_changed || !state.is_current(&hud, textures) {
    let mut uploads = StagingBatch::new(gpu);
    state.update_canvas(gpu, &mut hud, canvas, textures, &mut uploads)?;
    uploads.encode(encoder);
}
// In the pass, after the world:
hud.draw(&mut pass);
```

`is_current` tells you when an image of the canvas was removed or got new pixels. For a canvas that
changes every frame, `encode` is just as fast. Custom passes and pixel masks need `encode` too. The
[UI components](game-ui.md) are drawn this way by themselves.

To run your own GPU commands between two draws, put `canvas.custom_pass(key)`
where they belong and use `present_with`, `render_to_image_with` or
`prepare_with`. The closure gets the encoder, the target and the canvas's place
in it.

### Without a GPU

With `default-features = false`, `quasar-render-2d` has no GPU code.
`reference::rasterize(&canvas, &textures)` draws a canvas on the CPU and returns
RGBA pixels. It suits thumbnails and tests, but is too slow for a game.
