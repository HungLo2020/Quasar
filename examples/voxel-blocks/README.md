# Voxel Blocks

A small block game with a menu, saved worlds, two dimensions, creatures, flowing
water, content packs and multiplayer. It is also Quasar's
[stress test](#stress-testing) for voxel worlds.

```sh
cargo run --release -p voxel-blocks
cargo run --release -p voxel-blocks -- --help
```

The engine loads, lights, draws and saves the world through a `VoxelWorld`
component. The code here covers only the rules of this game. Blocks, pictures and
creatures are files in `assets/content/base`, and the screens and the world are
scene files in `scenes`.

## Controls

| Input | Action |
|---|---|
| `W/A/S/D`, mouse | Walk, look |
| `Space` | Jump, or fly up |
| `Left Shift` | Fly down |
| `F` | Toggle flying |
| `N` | Toggle night |
| Left mouse | Break the outlined block |
| Right mouse | Place the selected block |
| `1`-`9`, wheel | Select a block |
| `F11` | Fullscreen |
| `Escape` | Pause menu |

The purple gate behind the starting point leads to the Deep, a cavern with its own
blocks and creatures.

## Playing together

Choose "Let friends join" in the pause menu, or use the command line:

```sh
cargo run --release -p voxel-blocks -- --host 7600
cargo run --release -p voxel-blocks -- --join 127.0.0.1:7600 --name Ann
cargo run --release -p voxel-blocks -- --headless --host 7600 --ticks 100000   # a server
```

## Options worth trying

| Option | Effect |
|---|---|
| `--showcase` | A garden with colored light, flowing water, plants, biomes and distant terrain. Add `--night` to see the lamps |
| `--tall` | A world 384 blocks high with mountains and caves |
| `--far 3` | Simplified terrain beyond the view distance |
| `--pipeline assets/pipelines/dusk/pipeline.json` | Draw with a [shader pack](../../docs/render-graph.md) |
| `--pack tests/packs/foxes` | Add a creature and its den from a [content pack](../../docs/content.md) |
| `--world NAME` | Open or create a saved world without the menu |

Paths are looked up from the current folder, so run the last examples from
`examples/voxel-blocks`.

## Editing the world

```sh
cargo run --release -p voxel-blocks-editor
```

This opens `scenes/main.scene.json` in the [editor](../../docs/editor.md) with the
game's own terrain and renderer. Select the node `world` and press **Edit its
blocks**.

## The code

- [src/game.rs](src/game.rs): the game as one plugin, shared by the window, the
  server, the tests and the editor
- [src/world.rs](src/world.rs): light rules, digging and building, water
- [src/terrain.rs](src/terrain.rs): the ground of both dimensions
- [src/creatures.rs](src/creatures.rs): the gates, and
  [behaviours](../../docs/behaviours.md) for the creatures
- [src/menu.rs](src/menu.rs): what the buttons do
- [src/showcase.rs](src/showcase.rs): colored light and a custom vertex format

## Stress testing

`--headless` runs a fixed number of ticks without a window and prints a hash of the
world, how long it took to load, tick times and culling times. The result doesn't
depend on the number of threads.

```sh
cargo run --release -p voxel-blocks -- --headless --tall --travel --radius 32 --ticks 600
```

- `--travel` flies straight ahead, so new terrain loads in every tick.
- `--benchmark-file FILE` writes the numbers as JSON.
- `--screenshot FILE` renders the last tick to a picture.

[`budgets.json`](budgets.json) sets limits for time and memory.
`python3 tools/check_budgets.py --only voxel-blocks` checks them, and so does the
[Full checks](../../docs/releasing.md) workflow.

Guide: [Block worlds](../../docs/block-worlds.md)
