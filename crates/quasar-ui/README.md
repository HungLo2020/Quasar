# quasar-ui

The UI library of [Quasar](../../README.md): layout, widgets, focus for keyboard and
gamepad, text editing, themes, docking, translation, and
lists, trees and inspectors for large amounts of data. You can draw it with
`quasar-render-2d` or with your own renderer.

```rust
use quasar_ui::*;

let mut ui = Ui::new(Theme::modern());
let button = Widget::Button { text: UiText::literal("Resume"), action: Some(ActionId::new(1)) };
ui.add_root(button, LayoutItem::anchored(Anchor::Center), Layer::Normal, false);

// Every frame:
let window = Rect::new(0.0, 0.0, 1280.0, 720.0);
let frame = ui.update(&UiInput::default(), window, 1.0, Edges::ZERO, &MonospaceMeasure, 1.0 / 60.0);
if frame.events.contains(&UiEvent::Pressed(ActionId::new(1))) {
    println!("resume");
}
```

```toml
quasar-ui = { git = "https://github.com/HungLo2020/Quasar", features = ["input", "render2d"] }
```

No features are on by default:

| Feature | Adds |
|---|---|
| `input` | Input from `quasar-input`, and a screen to rebind keys |
| `controls-file` | Saving key bindings |
| `render2d` | `UiRenderer`, which draws on a `quasar-render-2d` canvas |
| `text`, `text-render2d` | Measuring and drawing with real fonts |
| `icons` | Named icons |
| `pictures`, `pictures-gpu` | Pictures loaded from files |
| `viewport-gpu` | A render target for a 3D view inside a panel |
| `accesskit` | Conversion to AccessKit, for screen readers |
| `config`, `serde`, `math` | Settings values, serializable themes and layouts, `quasar-math` conversions |

Games made with components usually use the `Ui` components of the `quasar` crate, which
are built on this library.

Guides: [UI library](../../docs/ui.md), [Lists, trees and
inspectors](../../docs/ui-data.md), [Game UI](../../docs/game-ui.md)
