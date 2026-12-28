# quasar-cook

Prepares a game's assets before it ships, for [Quasar](../../README.md): textures that
graphics cards read packed, models that load fast with their simpler versions made, and
shaders that are known to work. A game that ships its raw files works too.

```sh
cargo install --git https://github.com/HungLo2020/Quasar quasar-cook
quasar-cook --project my-game
```

It reads the folder `assets` and makes the folder `cooked`, or a bundle. Each file keeps
its path, so the game reads the one as it reads the other. The second time, only what
changed is made again.

```rust
use quasar_cook::{CookSettings, Cooker};

let settings = CookSettings::parse("my-game", r#"
    output = "game.qbundle"

    [[rule]]
    files = "sprites/hero.png"
    texture = { use = "color", packing = "bc7" }
"#).unwrap();
let cooker = Cooker::new(); // .with(a processor of your own)
assert!(settings.is_bundle());
```

```toml
quasar-cook = { git = "https://github.com/HungLo2020/Quasar" }
```

It is a tool for building the game: the finished game doesn't need it. It needs
Rust 1.98. Without the feature `shaders`, which is on by default, it doesn't check
shaders and builds without the 3D renderer.

Guide: [Cooking assets](../../docs/cooking.md)
