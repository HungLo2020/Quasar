# Nightwatch

A first-person shooter: hold an industrial courtyard against waves of zombies.
They find their way around crates and barricades, and a shot to the head counts
for more.

```sh
cargo run --release -p nightwatch
```

| Input | Action |
|---|---|
| WASD, mouse | Move, look |
| Left mouse | Fire; hold for repeated shots |
| 1, 2 | Pistol, rifle |
| R | Reload |
| Shift, Space | Sprint, jump |
| F | Flashlight |
| Escape, or a click while paused | Pause, go on |
| Q while paused | Quit |
| Enter after death | Start again |
| H, N | Shadows, normal maps off and on |
| F5 | Load the models and pictures again |
| F11 | Fullscreen |

The game is written without the ECS. Its world is plain Rust data that runs without a
window, a GPU or a sound device, and it uses only the Quasar crates it needs.

| File | What is in it |
|---|---|
| [src/world.rs](src/world.rs) | the rules: waves, weapons, zombies |
| [src/props.rs](src/props.rs), [src/collision.rs](src/collision.rs) | crates, barrels and walls, and the shapes that players, bullets and paths go around |
| [src/render.rs](src/render.rs) | the world, the weapon in front of it and the HUD in one frame, with shadows from the sun and the flashlight |
| [src/brush](src/brush/mod.rs), [src/brush_tool.rs](src/brush_tool.rs) | its own map format, and the tool that edits it in Quasar's editor ([MAPS.md](MAPS.md)) |
| [src/net.rs](src/net.rs) | a 60 Hz server that bots play on, with prediction and hits where the shooter saw them |
| [src/server.rs](src/server.rs) | another server, on the ECS, with 1,024 fixed places for things |
| [src/settings.rs](src/settings.rs) | settings from a file, the environment and the command line |

## Without a window

```sh
# Only the rules, without any graphics crate
cargo run -p nightwatch --no-default-features -- --headless --autoplay --ticks 1200 --seed 42

# A picture
cargo run -p nightwatch --no-default-features --features graphics -- \
  --headless --ticks 1 --autoplay --resolution 1280x720 --screenshot /tmp/nightwatch.png

# 64 bots against a server over a bad line
cargo run -p nightwatch --no-default-features -- --net-bots 64 --ticks 300

# Measure 180 frames; each one plays 1/60 of a second, however long it takes
cargo run --release -p nightwatch -- --autoplay --no-audio --frames 180 \
  --resolution 960x540 --benchmark-file /tmp/nightwatch.json
```

The same seed gives the same game on one kind of computer. `--no-shadows`,
`--no-normal-maps`, `--no-instancing` and `--no-culling` leave a part of the
drawing out, to see what it costs. `--help` lists the rest.

```sh
cargo test -p nightwatch --no-default-features
cargo test -p nightwatch -- --include-ignored --test-threads=1   # also draws it (needs a GPU)
```

The models are by [Kenney](https://kenney.nl) (CC0); [assets/README.md](assets/README.md)
lists them. `--asset-root PATH` plays with a changed copy. Sounds, walls and
floors are made in code.

Guides: [3D lighting](../../docs/render-3d-library.md), [Shadows](../../docs/render-3d-library.md),
[3D collision](../../docs/collision-3d.md) and [Networking](../../docs/networking.md).
All examples: [docs/examples.md](../../docs/examples.md).
