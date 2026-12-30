# Quasar

Quasar is a game engine for Rust, for 2D and 3D games. You describe a game with
components and scene files, write its rules as ECS systems, and ship an
ordinary Cargo binary. There is an editor, but you never need it: everything it
does can also be done in code or in a text file.

| ![Terra Nova](docs/assets/terra-nova.jpg) | ![Sunroom](docs/assets/sunroom.jpg) | ![Voxel Blocks](docs/assets/voxel-blocks.jpg) |
|---|---|---|
| `cargo run --release -p terra-nova` | `cargo run --release -p sunroom` | `cargo run --release -p voxel-blocks` |

- **[Documentation](https://hunglo2020.github.io/Quasar/)**: guides for every part of the engine
- **[What Quasar is, and what belongs in it](docs/what-quasar-is.md)**: its goals and its limits
- **[Getting started](docs/getting-started.md)**: make a small 3D game
- **[Examples](docs/examples.md)**: what each one shows
- **[Changelog](docs/changelog/CHANGELOG.md)**

> **Status:** Quasar is pre-1.0 and changes quickly; the changelog explains
> breaking changes. Linux x86-64 is the main runtime test platform. CI also
> compile-checks Windows and macOS; that is not equivalent to runtime, graphics
> or device testing on those platforms. See [supported development setups](docs/getting-started.md#platforms-and-toolchains).

## What's in it

- **Rendering**: a [standard renderer](docs/render-graph.md) for 2D and 3D with
  shadows, [physically based materials, bounced light and
  reflections](docs/realistic-lighting.md), glTF models, particles, fog and
  post-processing. You can add your own passes or replace it.
- **Physics**: [rigid bodies, characters and joints](docs/physics.md), simulated
  by Rapier, and [vehicles](docs/vehicles.md).
- **Worlds**: [voxel worlds](docs/block-worlds.md) with streaming and lighting,
  [terrain, sky, rain and water](docs/outdoor-worlds.md), and
  [tile worlds](docs/tile-worlds.md) larger than memory.
- **Gameplay**: [scenes and levels](docs/whole-games.md), [saved games](docs/saves.md),
  [multiplayer](docs/multiplayer.md), [pathfinding](docs/nav.md),
  [animation](docs/animation.md), [audio](docs/audio.md) and
  [UI](docs/game-ui.md).
- **Tools**: an [editor](docs/editor.md), a [console and remote
  control](docs/tools.md) for scripts and AI agents, hot reload and profiling.

The engine is built from about 60 crates. Each library (physics, voxels, audio,
UI and so on) also works on its own, without the ECS or the rest of the engine.
The [crate list](docs/crates.md) says what each one does.

## Quick start

The game libraries declare Rust 1.95 as their minimum. Use Rust 1.98 or
newer for the entire workspace, including the optional asset cooker. See
[platforms and toolchains](docs/getting-started.md#platforms-and-toolchains).
On Debian and Ubuntu, install these first:

```sh
sudo apt install build-essential pkg-config libasound2-dev libudev-dev \
    libwayland-dev libx11-dev libxkbcommon-dev libxkbcommon-x11-0
```

Then try an example:

```sh
git clone https://github.com/HungLo2020/Quasar
cd Quasar
cargo run --release -p island-chase
```

To start a game of your own, install the project tool and follow [Getting
started](docs/getting-started.md):

```sh
cargo install --locked --git https://github.com/HungLo2020/Quasar --features gui quasar-editor
quasar-editor new my-game
```

A game's code looks like this:

```rust
use quasar::prelude::*;

#[derive(Component)]
struct Spin(f32);

fn spin(clock: Res<Clock>, mut things: Query<(&Spin, &mut Transform)>) {
    let dt = clock.step_duration().as_secs_f32();
    for (spin, mut transform) in &mut things {
        transform.rotation *= quasar::math::Quat::from_rotation_y(spin.0 * dt);
    }
}

struct MyGame;

impl Plugin for MyGame {
    fn build(&self, app: &mut App) {
        app.add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
        app.add_systems(FixedTick, spin);
    }
}
```

## Working on Quasar

Use the full-workspace toolchain (Rust 1.98 or newer) for these checks.

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Tests that need a GPU are ignored by default; run them with
`-- --include-ignored`. Before adding a feature, read [what belongs in
Quasar](docs/what-quasar-is.md#what-belongs-in-it) and
[Architecture](docs/architecture.md). [Checks and releases](docs/releasing.md)
says what CI runs.

## License

[MIT](LICENSE)
