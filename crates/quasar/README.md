# quasar

The whole [Quasar](../../README.md) engine as one dependency. The runtime and the
ECS are always included, and every other part is behind a Cargo feature.

```rust
use quasar::prelude::*;

#[derive(Component)]
struct Spin(f32);

fn spin(mut things: Query<(&Spin, &mut Transform)>) {
    for (spin, mut transform) in &mut things {
        transform.rotation *= Quat::from_rotation_y(spin.0);
    }
}

let mut app = App::new();
app.add_plugins((ComponentsPlugin, StandardRenderPlugin::default()))
    .add_systems(FixedTick, spin);
app.world_mut().spawn((Mesh::default(), Spin(0.05)));
let code = quasar::runtime::run_windowed(app, WindowedConfig::default())?;
```

```toml
quasar = { git = "https://github.com/HungLo2020/Quasar", features = ["render", "physics-3d", "sound"] }
```

`cargo run -p quasar --example hello` runs a complete program.

| Feature | Adds |
|---|---|
| `desktop`, `multi_threaded` | Windows, and systems on several threads. On by default |
| `render`, `physics-2d`, `physics-3d`, `sound`, ... | Components for games. The guide lists [all of them](../../docs/components.md) |
| `render-3d`, `ui`, `net`, `audio`, ... | A single library, named after its crate and available as `quasar::render_3d` and so on |
| `gamepads` | Gamepad support. Needs `libudev-dev` to build on Linux |
| `full` | Everything except `gamepads` and `system-fonts` |

Every crate can also be used without this one.

Guides: [Getting started](../../docs/getting-started.md),
[Game components](../../docs/components.md),
[Apps and schedules](../../docs/runtime.md)
