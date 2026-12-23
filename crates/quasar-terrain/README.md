# quasar-terrain

Heightmap terrain and vegetation for [Quasar](../../README.md), editable at
runtime and with no size limit. It does not depend on the ECS or a renderer.

```rust
use quasar_terrain::{Brush, Grounds, Land, LandSettings, Stroke};
use std::sync::Arc;

let shape = Arc::new(|x: f32, _z: f32| (x * 0.05).sin() * 4.0);
let mut land = Land::new(shape, Grounds::default(), LandSettings::default());

let brush = Brush { at: [10.0, 0.0], radius: 6.0, ..Brush::default() };
land.apply(&brush, &Stroke::Raise(3.0));

println!("{:?} {:?}", land.height(10.0, 0.0), land.ground(10.0, 0.0));
```

- `Land`: height, normal and material at any point, raycasts, and brushes that
  raise, flatten, smooth, paint and cut holes. Heights come from a
  `HeightPicture` or a function.
- `Grounds`: up to eight materials, placed by height and slope from a JSON file.
- `Plants`: vegetation placed by the rules in `PlantKinds`, which can be removed
  and added one by one.
- `Detail` and `Tile`: level of detail. Selects the tiles to draw, and builds
  them on any thread.
- `Changes`: edits, stored as JSON apart from the original heights.

```toml
quasar-terrain = { git = "https://github.com/HungLo2020/Quasar" }
```

In the `quasar` crate, use the `terrain` feature, which also adds the `Terrain`
and `Foliage` components.

Guide: [Outdoor worlds](../../docs/outdoor-worlds.md)
