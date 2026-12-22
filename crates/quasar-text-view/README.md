# quasar-text-view

What a text editor shows: a view of a `quasar-document` text, laid out with
`quasar-text`. Files of 100 MB scroll and take typing without a hitch, because
only the lines on screen are laid out.

- Any font, size and script: proportional and monospace fonts, emoji, Chinese,
  Arabic, Hebrew.
- Word wrap at the view's width, or scrolling sideways.
- Folding, with marks beside the line numbers.
- Several cursors, selecting with the mouse, and Up, Down, Home and End that go
  by the rows on screen.
- Smooth scrolling and a scroll bar.
- Input methods: the text being composed shows at the cursor.
- Syntax colours, search results, underlines and marks, given as ranges of the
  text.

A view gives a flat list of rectangles and glyphs. Draw them with your own
renderer, or with `TextViewPainter` (feature `render-2d`). Tests and tools need
no window.

## Using it

```toml
[dependencies]
quasar-text-view = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
the `text-view` feature (`quasar::text_view`).

```rust,no_run
use quasar_document::{Document, TextCommand, TextEditor};
use quasar_text::{FontStack, TextStyle};
use quasar_text_view::{Decorations, TextView, ViewColors, ViewOptions};
use std::sync::{Arc, Mutex};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut fonts = FontStack::new();
    fonts.add_bytes("sans", std::fs::read("sans.ttf")?);
    let fonts = Arc::new(Mutex::new(fonts.build("en-US")?));

    let mut editor = TextEditor::new(Document::new("Hello\nworld"));
    let mut view = TextView::new(fonts, TextStyle::new(15.0))?;
    view.set_options(ViewOptions { wrap: true, ..ViewOptions::default() });
    view.run(&mut editor, TextCommand::Type { text: "Oh. ".into() });

    // Each frame:
    view.set_size([800.0, 600.0]);
    let scrolling = view.update(&editor, 1.0 / 60.0); // true: draw another frame
    let corner = [0.0, 0.0];
    let paint = view.paint(&editor, corner, &ViewColors::DARK, &Decorations::default());
    println!("{} things to draw, scrolling: {scrolling}", paint.len());
    Ok(())
}
```

Send commands through `TextView::run`, so that moving goes by what is on screen
and the cursor stays in view. Give the mouse to `press`, `drag` and `release`,
the wheel to `glide_by`, and text being composed to `set_preedit`.

The guide, with colours and drawing:
[Showing the text](../../docs/text-editors.md#showing-the-text).

## Features

| Feature | Adds |
|---|---|
| `render-2d` | `TextViewPainter`, which draws views on a `quasar-render-2d` canvas |
| `ui` | `access_text` and `select_places`: the text that shows, for a screen reader through `quasar-ui` |

## Limits

- A line of more than 10,000 bytes (`ViewOptions::long_line`) is laid out on a
  grid of equal cells, left to right. That keeps a file of one 20 MB line quick,
  but such a line has no kerning, ligatures or right-to-left order.
- Left and Right follow the order of the text, not of the screen, inside
  right-to-left text.
- A view belongs to one document. Make a new view for another.

## Tests

```sh
cargo test -p quasar-text-view --all-features
cargo run --release -p quasar-text-view --example large_file -- --check
```

The example times a 100 MB file of 600,000 lines and fails when a frame takes too
long.

All crates: [docs/crates.md](../../docs/crates.md).
