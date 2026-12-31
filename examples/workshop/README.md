# Workshop

Fit out a buggy from a catalog of 12,000 parts: what an inventory, a vehicle
builder or a tool looks like with `quasar-ui`, without the ECS or the editor.

![A parts browser, a tree of the buggy's pieces, a plan and an inspector for three selected lamps](../../docs/assets/workshop.png)

```sh
cargo run --release -p workshop
cargo run -p workshop -- --headless --do "search kestrel wheel" --do "part 1203,1683" --do fit
cargo run -p workshop -- --do "piece 8,9,10" --do "set level 40" --screenshot /tmp/w.png --size 2400x1440 --scale 2
```

`--help` lists the options. `--do` gives the program commands, which do the same as the
buttons and lists. The vehicle and the panes are kept in the per-user folder, or in the
one that `--folder` names.

## What it demonstrates

- `Browser`: 12,000 records with a search, categories, headings and a button, of which
  only the rows in view exist as widgets.
- `TreeList`: the pieces of the buggy, moved by dragging. Parts are dragged onto it from
  the browser.
- `Inspector`: the settings of one or several pieces, from the program's own structs. It
  has sliders, a color picker, a check that refuses bad values, and one undo step for
  each change.
- `SplitPanes`: panes that are resized, folded and remembered.
- `Widget::Custom`: a plan that the program draws in a pane, and that can be clicked.

`src/vehicle.rs` and `src/parts.rs` know nothing about the UI, `src/app.rs` is the whole
program without a window, and `src/window.rs` is everything that needs one. The guide is
[docs/ui-data.md](../../docs/ui-data.md).

## Controls

| Input | Action |
|---|---|
| Double-click a part, or drag it onto a piece | Fit it |
| Click, `Ctrl`+click, `Shift`+click, `Ctrl+A` | Select one or several |
| Drag a piece | Move it, with everything on it |
| Drag a field's label or letter | Change a number; `Escape` puts it back |
| Drag a handle, or arrows on it | Resize the panes; `Enter` folds, `Delete` resets |
| `Ctrl+Z`, `Ctrl+Y` | Undo, redo; in a text box first what was typed there |

## Tests

```sh
cargo test -p workshop --no-default-features   # without a window
```
