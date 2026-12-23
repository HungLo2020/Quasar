# quasar-tilemap

Tile maps for [Quasar](../../README.md). It reads and writes
[Tiled](https://www.mapeditor.org/) JSON and Quasar's own map format, answers what is
solid or can be climbed, picks edge tiles automatically, and draws layers with
`quasar-render-2d`.

```rust
use quasar_tilemap::{Grid, load};

let (map, _assets) = load("assets/maps/cave.tmj")?;
let level = Grid::new(&map, "solid")?;

// In tiles: is anything with the property `solid` there?
if level.is_solid(12, 7) {
    println!("blocked");
}
```

```toml
quasar-tilemap = { git = "https://github.com/HungLo2020/Quasar" }
```

In the `quasar` crate, the feature `tilemap` also adds the `TileMap` component, which
draws a map and makes it solid.

| Feature | Adds |
|---|---|
| `render-2d` (default) | Drawing map layers on a `Canvas` |
| `png` (default) | Loading tileset pictures, and the `preview` command |
| `liquid` | Water and lava, with `quasar-liquid` |
| `lights` | Light and shadows from tiles |

The crate has a command-line tool that checks, converts, edits and previews maps:

```sh
cargo run -p quasar-tilemap -- inspect templates/game2d/assets/maps/main.tilemap.json
```

Guide: [Tile worlds](../../docs/tile-worlds.md). File format:
[schema-v1.json](schema-v1.json)
