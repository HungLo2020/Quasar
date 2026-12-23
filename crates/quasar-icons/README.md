# quasar-icons

Icons by name for [Quasar](../../README.md), drawn from SVG at the size you ask for.
70 icons for toolbars, menus and lists are built in, such as `open`, `save`, `search`
and `settings`. The files are in [`icons/`](icons).

```rust
use quasar_icons::IconSet;

let mut icons = IconSet::builtin();
icons.add_svg("logo", &std::fs::read("assets/logo.svg")?)?;
let icon = icons.render("save", 32).expect("a built-in icon");
println!("{} RGBA bytes", icon.rgba.len());
```

```toml
quasar-icons = { git = "https://github.com/HungLo2020/Quasar" }
```

`currentColor` in an SVG is drawn white, so that you can tint the icon. Text and
embedded pictures in an SVG are left out.

To show icons in a UI, use the feature `icons` of `quasar-ui`:
`ui.set_icon(id, Some(Icon::new("save")))`. In the `quasar` crate the feature is also
called `icons`.

To add a built-in icon, draw it on a 16 by 16 grid with lines 1 unit wide in
`currentColor`, centered on half units (`7.5`, not `7`). Save it as
`icons/<name>.svg`, add the name to the list in `src/lib.rs` and run
`cargo test -p quasar-icons`.

Guide: [Desktop programs](../../docs/desktop-programs.md)
