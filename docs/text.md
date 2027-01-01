# Text

Quasar draws text with TrueType and OpenType fonts (`.ttf`, `.otf`) in almost any
script, and with bitmap fonts for pixel games.

- For labels, menus and HUDs, use the [`Ui` components](game-ui.md). Set the font in
  `UiSettings::font`.
- For a word in the world, such as a name above a door, use the `Text` component.
- To draw text yourself, use `quasar-text` or `PictureFont`, described here.

## Text in the world

`Text` is a component that draws one line of text facing its entity's +Z axis. The
text starts at the entity and runs to the right; it can't be centered. `size` is its
height in world units:

```rust
commands.spawn((
    Text { text: "Shop".into(), size: 0.5, color: [1.0, 0.9, 0.6, 1.0] },
    Transform::from_xyz(0.0, 2.5, 0.0),
));
```

Lights don't affect it, and it is drawn over sprites and transparent objects.
Characters that DejaVu Sans doesn't have are missing.

## Fonts and layout

`quasar-text` (feature `text`) does shaping, font fallback, line breaking and caret
positions. It needs no window or GPU.

<!-- sample: use quasar_text::*; -->
```rust
use quasar_text::{FontStack, TextStyle};

let mut fonts = FontStack::new();
fonts.add_path("assets/fonts/DejaVuSans.ttf")?;
fonts.add_path("assets/fonts/NotoSansDevanagari.ttf")?;
fonts.with_default_family("DejaVu Sans");
let mut engine = fonts.build("en-US")?;

// 20 pixels high, wrapped at 480 pixels.
let style = TextStyle::new(20.0).with_wrap(TextWrap::Word);
let layout = engine.layout("Hello, नमस्ते", &style, Some(480.0))?;
println!("{} x {}", layout.width(), layout.height());
```

Characters that the chosen family doesn't have come from the other registered fonts,
in the order you added them. Only those fonts are used, so text looks the same on every
computer. Quasar includes no fonts for Chinese, Japanese, Korean or emoji; add one if
players can type names or chat.

`TextStyle` also sets the family, weight, italics, line height and alignment, each
with a `with_` method. Sizes are in physical pixels, so multiply by the window's
scale factor. `with_cell` puts glyphs on a grid, for terminals and code.

A `TextLayout` has what a text editor needs. `caret(index)` gives the
position of a caret, `hit(x, y)` the character at a point, and
`selection_rects(from, to)` the boxes to highlight. `previous_boundary` and
`next_boundary` step over whole characters, including accents and emoji made of several
code points. The engine caches layouts, so you can ask for the same one every frame.

Right-to-left and joined scripts such as Arabic, Hebrew and Hindi work, also mixed
within a line. Vertical text and variable font axes are not supported.

### Installed fonts

A desktop program can use the fonts on the computer. Turn on `system-fonts`:

<!-- sample: skip, the feature is not part of full -->
```rust
let system = SystemFonts::scan();
let mut fonts = FontStack::new();
fonts.with_system_fonts(&system);
if let Some(family) = system.default_family() {
    fonts.with_default_family(family);
}
```

`system.families()` lists them, for a font menu.

## Drawing text

`GlyphCache` turns a layout into rectangles that show parts of a texture. With the
feature `text` of `quasar-render-2d`, `GpuTextAtlas` uploads that texture:

<!-- sample: use quasar_render_2d::{Gpu, RenderState2D, Textures}; use quasar_text::{TextEngine, TextLayout};
let (gpu, mut state, mut textures, mut engine, layout): (Gpu, RenderState2D, Textures, TextEngine, TextLayout) = todo!(); -->
```rust
use quasar::render_2d::{Canvas, GpuTextAtlas};
use quasar_text::{AtlasConfig, GlyphCache};

// Once:
let mut glyphs = GlyphCache::new(AtlasConfig::default())?;
let mut atlas = GpuTextAtlas::new();

// Every frame:
let mut canvas = Canvas::new(1280, 720)?;
atlas.prepare(&mut state, &gpu, &mut textures, &mut glyphs, |glyphs| {
    glyphs.warm(&mut engine, &layout); // everything that is drawn this frame
})?;
let frame = glyphs.frame(&mut engine, &layout, [20.0, 20.0], [255, 255, 255, 255]);
atlas.draw(&mut canvas, frame.quads);
```

For your own renderer, `atlas()` has the pages as RGBA bytes with a version number
that changes when they do. Clear it when `is_full` is true and warm it again. A glyph
is rasterized once per size. If the text is scaled when it is drawn, `set_density`
keeps it sharp.

To put pictures of your own rasterizer on the same kind of page, give them to
`GlyphAtlas::insert` as `RasterGlyph`s. An uncached key must supply exactly one byte
per mask pixel or four bytes per RGBA pixel; a size/data mismatch returns
`TextError::InvalidGlyph` before changing a page or entry. A valid bitmap that is
too large or has no room returns `TextError::AtlasFull`. An already cached key returns
its existing entry without inspecting the new bitmap.

## Text in the UI

The [UI library](ui.md) uses the built-in 5x7 font until you give it a
`TextRenderer` (feature `text-render2d` of `quasar-ui`):

<!-- sample: use std::{cell::RefCell, rc::Rc}; use quasar_text::FontStack; use quasar_ui::*;
use quasar_render_2d::{Canvas, Gpu, RenderState2D, Textures};
let (fonts, mut ui, mut state, gpu, mut textures, mut canvas): (FontStack, Ui, RenderState2D, Gpu, Textures, Canvas) = todo!();
let input = UiInput::default(); let window = Rect::ZERO; let (scale, dt) = (1.0, 0.0); -->
```rust
let engine = Rc::new(RefCell::new(fonts.build("en-US")?));
let styles = UiTextStyles::new("DejaVu Sans");
let renderer = TextRenderer::new(engine, styles, TextRendererOptions::default())?;
let measure = renderer.measure();
let mut painter = UiRenderer::new();
painter.enable_text(renderer);

// Every frame:
ui.update(&input, window, scale, Edges::ZERO, &measure, dt);
painter.prepare_text(&mut state, &gpu, &mut textures, &ui)?;
painter.draw(&mut canvas, &ui);
```

Pass the same `measure` to `update`, so that widgets have room for the letters that
are drawn. `UiTextStyles` sets the font, weight and line height for body text,
headings, small and dimmed text.

## Bitmap fonts

`PictureFont` in `quasar-render-2d` draws a bitmap font on a `Canvas`. It reads `.fnt`
files in the text format of BMFont, which most bitmap font tools can export:

<!-- sample: use quasar_render_2d::{Canvas, Image, Textures};
let mut textures = Textures::default(); let mut canvas = Canvas::new(320, 180)?; -->
```rust
use quasar_render_2d::{LetterLook, LetterShadow, PictureFont, ShadowColor};

let (mut font, pictures) = PictureFont::from_fnt(&std::fs::read_to_string("pixel.fnt")?)?;
for (number, name) in pictures.iter().enumerate() {
    let sheet = textures.insert(Image::load_png(name)?);
    font.page_mut(number as u16).unwrap().texture = Some(sheet);
}

let mut look = LetterLook::new([255, 230, 120, 255]);
look.bold = true;
look.shadow = Some(LetterShadow::new(ShadowColor::Darker(0.25)));
font.draw(&mut canvas, "New world", [20.0, 20.0], 16.0, &look);
```

Kerning in the file is ignored. For even pixels, draw at whole multiples of the font's
`size`. `measure`, `caret_x` and `caret_index` tell you how wide text is and where a
caret goes.

`LetterLook` also has italics, underline, strike-through and a color. The font's own
fields, such as `bold` and `lean`, set how strong these effects are.

To define a font in code, start with `PictureFont::new(size)`, add sheets with
`add_page` and letters with `set`. `set_fallback` names a font for letters that are
missing. `PictureFont::built_in()` is the 5x7 font of `Canvas::text`.

Letters go from left to right, one for each character. Use a real font for scripts
that join letters or run from right to left.

For a UI, set `UiSettings::font` to a `.fnt` in the asset folder, with its pictures
beside it. With the UI library, use `PictureText`:

<!-- sample: use quasar_ui::*; use quasar_render_2d::{Canvas, LetterShadow, PictureFont, ShadowColor};
let (font, large, mut painter, mut ui, mut canvas): (PictureFont, PictureFont, UiRenderer, Ui, Canvas) = todo!();
let input = UiInput::default(); let window = Rect::ZERO; let (scale, dt) = (1.0, 0.0); -->
```rust
use quasar_ui::{PictureFace, PictureText, TextStyle};

let title = PictureFace::from(large).with_shadow(LetterShadow::new(ShadowColor::Darker(0.25)));
let text = PictureText::new(font).with_face(TextStyle::Heading, title);
painter.set_picture_text(Some(text.clone()));

// Every frame:
ui.update(&input, window, scale, Edges::ZERO, &text, dt);
painter.draw(&mut canvas, &ui);
```

`with_shaped(renderer.measure())` draws the letters it lacks in a real font. Then also
call `enable_text` and `prepare_text` as above.
