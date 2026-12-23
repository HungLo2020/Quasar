# quasar-runtime

The application layer of [Quasar](../../README.md): `App`, plugins, schedules, the
fixed-rate `Clock`, and the loops that run a game in a window, without one, or
as a server.

```rust
use quasar_ecs::prelude::*;
use quasar_runtime::{App, FixedTick, Startup};

#[derive(Component)]
struct Age(u32);

let mut app = App::new();
app.add_systems(Startup, |mut commands: Commands| {
    commands.spawn(Age(0));
});
app.add_systems(FixedTick, |mut ages: Query<&mut Age>| {
    for mut age in &mut ages {
        age.0 += 1;
    }
});
app.run_ticks(20);
```

```toml
quasar-runtime = { git = "https://github.com/HungLo2020/Quasar" }
```

To run an app from a loop you already have, call `App::frame`:
`cargo run -p quasar-runtime --example own_loop`.

| Feature | Adds |
|---|---|
| `desktop` | `run_windowed` |
| `multi_threaded` | Systems that don't conflict run in parallel |
| `gamepads` | Gamepads in windowed apps. Needs `libudev-dev` to build on Linux |

Guide: [Apps and schedules](../../docs/runtime.md)
