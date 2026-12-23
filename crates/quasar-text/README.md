# quasar-text

Fonts, text shaping and line layout for [Quasar](../../README.md). It handles
right-to-left and joined scripts, finds missing letters in other fonts, and gives
caret and selection positions for text editing. Shaping is done by
[cosmic-text](https://github.com/pop-os/cosmic-text).

```rust
use quasar_text::{FontStack, TextStyle, TextWrap};

let mut fonts = FontStack::new();
fonts.add_path("assets/fonts/DejaVuSans.ttf")?;
let mut engine = fonts.build("en-US")?;

let style = TextStyle::new(20.0).with_wrap(TextWrap::Word);
let layout = engine.layout("Hello, world", &style, Some(480.0))?;
println!("{} x {}", layout.width(), layout.height());
```

```toml
quasar-text = { git = "https://github.com/HungLo2020/Quasar" }
```

In the `quasar` crate it is the feature `text`.

| Feature | Adds |
|---|---|
| `system-fonts` | The fonts installed on the computer |
| `serde` | Serializable text styles |

`GlyphCache` turns layouts into textured rectangles for any renderer. The feature `text`
of `quasar-render-2d` uploads the textures, and `text-render2d` of `quasar-ui` uses them
for widgets.

Guide: [Text](../../docs/text.md)
