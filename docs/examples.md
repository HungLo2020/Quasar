# Examples

Run an example with `cargo run -p` and its name, or `cargo run --release -p` for the
larger ones. Its README has the controls and the options. Most can also run without a
window and save a picture.

If you are new, read [Cellar Key](https://github.com/HungLo2020/Quasar/tree/main/examples/cellar-key) first. It is a whole small game in about 400 lines.

## Games

| Example | Read it for |
|---|---|
| [Cellar Key](https://github.com/HungLo2020/Quasar/tree/main/examples/cellar-key) | A menu, a loading bar, pausing, two scenes, saved games and friends who join ([guide](whole-games.md)) |
| [Island Chase](https://github.com/HungLo2020/Quasar/tree/main/examples/island-chase) | A 2D game from a map made in Tiled, where the scene file does most of the work ([guide](components.md)) |
| [Delve](https://github.com/HungLo2020/Quasar/tree/main/examples/delve) | Digging in a 2D world of 8,400 by 2,400 tiles, with darkness, water and crawlers that find their way ([guide](tile-worlds.md)) |
| [Outpost](https://github.com/HungLo2020/Quasar/tree/main/examples/outpost) | A backpack, chests, crafting, and walls that snap together ([slots](components.md#slots-to-drag-from)) |
| [Terra Nova](https://github.com/HungLo2020/Quasar/tree/main/examples/terra-nova) | Land without an end, weather, a rising sea, plants, a rover and rafts ([outdoor worlds](outdoor-worlds.md), [vehicles](vehicles.md)) |
| [Sunroom](https://github.com/HungLo2020/Quasar/tree/main/examples/sunroom) | Realistic light: metal, tiles, mirrors and light that bounces, each with a key to turn it off ([guide](realistic-lighting.md)) |
| [Voxel Blocks](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks) | A block game with saved worlds, a second dimension, creatures, friends and an editor of its own ([guide](block-worlds.md#putting-a-large-game-together)). It is also the voxel stress test |

## Games without the ECS

These use some of Quasar's crates and keep their own data.

| Example | Read it for |
|---|---|
| [Pong](https://github.com/HungLo2020/Quasar/tree/main/examples/pong) | The smallest one: 2D drawing, keys that can be changed, recording and replay |
| [Nightwatch](https://github.com/HungLo2020/Quasar/tree/main/examples/nightwatch) | A shooter with shadows, animated models, zombies that find their way, and a server with bots |
| [Voxel Drift](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-drift) | A smooth asteroid to drill, ships of blocks that break apart, and a planet with ground on every side ([guide](voxel.md)) |

## Desktop programs

| Example | Read it for |
|---|---|
| [Desktop Notes](https://github.com/HungLo2020/Quasar/tree/main/examples/desktop-notes) | Menus, file pickers, the desktop's look and fonts, and a window that uses no CPU while nothing happens ([guide](desktop-programs.md)) |
| [Picture Shelf](https://github.com/HungLo2020/Quasar/tree/main/examples/picture-shelf) | A thousand pictures loaded while you scroll, and a long job that can be cancelled ([guide](desktop-programs.md#pictures-from-files)) |

## The editor

[Editor Hello](https://github.com/HungLo2020/Quasar/tree/main/examples/editor-hello) (`cargo run -p editor-hello-editor`) is a new project as the editor makes
it, used by the editor's tests ([guide](editor.md)). To start a game, use
[the launcher](editor.md#starting-a-project-the-launcher-and-new) and not this copy.

## One file each

| File | What it shows | Run it |
|---|---|---|
| [hello.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar/examples/hello.rs) | The smallest game on the engine | `cargo run -p quasar --features tools --example hello` |
| [own_loop.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-runtime/examples/own_loop.rs) | A game that keeps its own loop and data and lets Quasar run its systems | `cargo run -p quasar-runtime --example own_loop` |
| [framebuffer.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-2d/examples/framebuffer.rs) | A picture that the program draws itself, pixel by pixel | `cargo run -p quasar-render-2d --features native --example framebuffer` |
| [with_2d.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-3d/examples/with_2d.rs) | 3D and 2D in one frame, with a window loop of the program's own | `cargo run -p quasar-render-3d --example with_2d` |
| [net_duel.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-net/examples/net_duel.rs) | Two players over the network, without the ECS | `cargo run -p quasar-net --example net_duel` |

Other crates have examples of their own in their `examples` folder.
