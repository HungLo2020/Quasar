# quasar-tilemap

Tile maps for [Quasar](../../README.md). It reads and writes
[Tiled](https://www.mapeditor.org/) JSON and Quasar's own map format, answers collision
and object queries, picks edge tiles automatically, and draws layers with
`quasar-render-2d`.

```rust
use quasar_tilemap::{Bounds, Runtime, load};

let (map, _assets) = load("assets/maps/cave.tmj")?;
let level = Runtime::new(map)?;

// In map pixels, on layer 1, against tiles with the property `solid`.
let player = Bounds { x: 40.0, y: 32.0, width: 12.0, height: 16.0 };
if level.collides(1, player, "solid")? {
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
