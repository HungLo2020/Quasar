# quasar

Quasar's integrated engine layer in one dependency.

`quasar` re-exports the runtime (`runtime`) and ECS (`ecs`), which are
always present, and every other Quasar crate behind a Cargo feature of
the same name (`render-3d` is `render_3d`, `vulkanic-gal` is `gal`).
`full` enables everything. Every crate stays usable on its own; this
crate only gathers them.

```toml
[dependencies]
quasar = { git = "https://github.com/HungLo2020/Quasar", features = ["tools", "render-3d"] }
```

```rust
use quasar::prelude::*;

#[derive(Component)]
struct Spin(f32);

let mut app = App::new();
app.add_systems(Startup, |mut c: Commands| { c.spawn(Spin(0.0)); })
    .add_systems(FixedTick, |mut q: Query<&mut Spin>| for mut s in &mut q { s.0 += 0.1; });
std::process::exit(run_headless(app, HeadlessRun::fixed(100, std::time::Duration::from_millis(50))));
```

Guide: [Engine layer](../../docs/engine-layer.md). All crates: [docs/crates.md](../../docs/crates.md).
