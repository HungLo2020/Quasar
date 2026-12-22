# quasar-icons

Icons by name, drawn from SVG at the exact pixel size asked for.

- `IconSet::builtin()` has 58 icons of Quasar's own for toolbars, menus and
  lists: `open`, `save`, `search`, `play`, `settings` and so on. `BUILTIN` lists
  the names; the files are in [`icons/`](icons).
- `add_svg(name, bytes)` adds a program's own icon or replaces one.
- `render(name, pixels)` gives straight-alpha RGBA and remembers it.

`currentColor` is drawn white, so an icon can be tinted to the text colour;
other colours stay. Lines in the built-in icons fall on whole pixels at 16 and
32 pixels. An SVG cannot make the program open other files.

The crate needs no window, GPU or other Quasar crate. Feature `icons` of
`quasar-ui` shows these icons on buttons, labels and menu items:
[docs/desktop-programs.md](../../docs/desktop-programs.md#icons).

## Using it

```toml
[dependencies]
quasar-icons = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `icons` feature (`quasar::icons`).

## Adding a built-in icon

Draw it on a 16 by 16 grid with 1-unit `currentColor` lines through half
coordinates (`7.5`, not `7`), save it as `icons/<name>.svg` and add the name to
the list in `src/lib.rs`. `cargo test -p quasar-icons` checks that it draws, fits
and stays white.

All crates: [docs/crates.md](../../docs/crates.md).
