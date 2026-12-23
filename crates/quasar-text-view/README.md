# quasar-text-view

The visible part of a text editor for [Quasar](../../README.md): it lays out a
`quasar-document` text with any font and script, handles the mouse, scrolling, word
wrap and folding, and returns a list of rectangles and glyphs to draw. Only visible
lines are laid out, so files of 100 MB scroll smoothly.

```rust,no_run
use quasar_document::{Document, TextCommand, TextEditor};
use quasar_text::{FontStack, TextStyle};
use quasar_text_view::{Decorations, TextView, ViewColors};
use std::sync::{Arc, Mutex};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut fonts = FontStack::new();
    fonts.add_bytes("sans", std::fs::read("sans.ttf")?);
    let fonts = Arc::new(Mutex::new(fonts.build("en-US")?));

    let mut editor = TextEditor::new(Document::new("Hello\nworld"));
    let mut view = TextView::new(fonts, TextStyle::new(15.0))?;
    view.run(&mut editor, TextCommand::Type { text: "Oh. ".into() });

    // Each frame:
    view.set_size([800.0, 600.0]);
    let scrolling = view.update(&editor, 1.0 / 60.0); // true: draw another frame
    let paint = view.paint(&editor, [0.0, 0.0], &ViewColors::DARK, &Decorations::default());
    println!("{} things to draw, scrolling: {scrolling}", paint.len());
    Ok(())
}
```

```toml
quasar-text-view = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | |
|---|---|
| `render-2d` | `TextViewPainter`, which draws a view on a `quasar-render-2d` canvas |
| `ui` | Screen reader support for a view inside a `quasar-ui` interface |

In the `quasar` crate, use the `text-view` feature.

Inside right-to-left text, the Left and Right keys follow the order of the characters
in the file, not on the screen.

Guide: [Text editors and terminals](../../docs/text-editors.md#showing-the-text)
