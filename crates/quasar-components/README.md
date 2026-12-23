# quasar-components

The components of [Quasar](../../README.md)'s entities: `Transform`, `Mesh`,
`Sprite`, `Body`, `Sound`, `UiButton` and the rest. Except for transforms, smooth
movement and [behaviours](../../docs/behaviours.md), this crate contains only the data.
[`quasar-systems`](../quasar-systems/README.md) and
[`quasar-render-standard`](../quasar-render-standard/README.md) make the
components work, so tools and servers can read scenes without a renderer or a
physics engine.

```rust
use quasar_components::{ComponentsPlugin, Transform};
use quasar_ecs::prelude::*;
use quasar_runtime::App;

let mut app = App::new();
app.add_plugins(ComponentsPlugin);
let world = app.world_mut();
let car = world.spawn(Transform::from_xyz(5.0, 0.0, 0.0)).id();
world.spawn((Transform::from_xyz(0.0, 1.0, 0.0), ChildOf(car)));
app.run_ticks(1);
```

```toml
quasar-components = { git = "https://github.com/HungLo2020/Quasar" }
```

In the `quasar` crate this is the feature `components`, which every feature that
adds components turns on.

Guide: [Game components](../../docs/components.md)
