# Examples

Run an example with `cargo run -p` and its name, or `cargo run --release -p` for the
larger ones. Its README has the controls and the options. Most can also run without a
window and save a picture.

If you are new, read [Cellar Key](https://github.com/HungLo2020/Quasar/tree/main/examples/cellar-key) first. It is a whole small game in about 400 lines.

## Games

| Example | Read it for |
|---|---|
| [Cellar Key](https://github.com/HungLo2020/Quasar/tree/main/examples/cellar-key) | Menus, loading screens, pausing, several scenes, saved games and multiplayer ([guide](whole-games.md)) |
| [Island Chase](https://github.com/HungLo2020/Quasar/tree/main/examples/island-chase) | A 2D game on a [Tiled](https://www.mapeditor.org) map, where the scene file does most of the work ([guide](components.md)) |
| [Delve](https://github.com/HungLo2020/Quasar/tree/main/examples/delve) | A generated 2D world of 8,400 by 2,400 tiles, with digging, lighting, liquids and pathfinding enemies ([guide](tile-worlds.md)) |
| [Outpost](https://github.com/HungLo2020/Quasar/tree/main/examples/outpost) | Inventory, chests, crafting, and building with snapping walls ([drag and drop](game-ui.md#drag-and-drop)) |
| [Terra Nova](https://github.com/HungLo2020/Quasar/tree/main/examples/terra-nova) | Endless terrain, weather, water, plants, a rover and rafts ([outdoor worlds](outdoor-worlds.md), [vehicles](vehicles.md)) |
| [Sunroom](https://github.com/HungLo2020/Quasar/tree/main/examples/sunroom) | PBR materials, bounced light and reflections, with keys that turn each lighting effect off ([guide](realistic-lighting.md)) |
| [Courtyard](https://github.com/HungLo2020/Quasar/tree/main/examples/courtyard) | Animated figures: walking at any speed, feet on stairs, a hand on a lever, a gate that opens, falling over, and a guard who uses another figure's clips ([guide](animation.md)) and decides by a [behaviour tree](behaviour-trees.md). Its banners and embers have [shaders](material-shaders.md), and moss grows on its walls by a [material graph](material-graphs.md). A screen shows what a [camera](rendering-3d.md#cameras-that-draw-into-a-picture) outside the gate sees |
| [Voxel Blocks](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks) | A block game with saved worlds, a second dimension, creatures, multiplayer and its own editor ([guide](block-worlds.md#a-complete-game)). It is also the voxel stress test |

## Games without the ECS

These use some of Quasar's crates and keep their own data.

| Example | Read it for |
|---|---|
| [Pong](https://github.com/HungLo2020/Quasar/tree/main/examples/pong) | The smallest one: 2D drawing, rebindable keys, recording and replay |
| [Nightwatch](https://github.com/HungLo2020/Quasar/tree/main/examples/nightwatch) | A shooter with shadows, animated models, pathfinding zombies, and a server with bots |
| [Voxel Drift](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-drift) | A diggable smooth asteroid, block ships that break apart, and a planet you can walk around ([guide](voxel.md)) |

## Desktop programs

| Example | Read it for |
|---|---|
| [Desktop Notes](https://github.com/HungLo2020/Quasar/tree/main/examples/desktop-notes) | Menus, file pickers, the system theme and fonts, and a window that uses no CPU while idle ([guide](desktop-programs.md)) |
| [Picture Shelf](https://github.com/HungLo2020/Quasar/tree/main/examples/picture-shelf) | A thousand pictures loaded while you scroll, and a long job that can be cancelled ([guide](desktop-programs.md#pictures-from-files)) |
| [Workshop](https://github.com/HungLo2020/Quasar/tree/main/examples/workshop) | A catalog of 12,000 parts, a tree, an inspector for several things at once, undo, and panes the user resizes ([guide](ui-data.md)) |

## The editor

[Editor Hello](https://github.com/HungLo2020/Quasar/tree/main/examples/editor-hello) (`cargo run -p editor-hello-editor`) is the project template, kept in the workspace
for the editor's tests ([guide](editor.md)). To start a game, use
[the launcher](editor.md#creating-a-project) and not this copy.

## One file each

| File | What it shows | Run it |
|---|---|---|
| [hello.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar/examples/hello.rs) | The smallest app: three balls that bounce, printed as text without a window | `cargo run -p quasar --features tools --example hello` |
| [own_loop.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-runtime/examples/own_loop.rs) | A game with its own loop and data that drives the runtime | `cargo run -p quasar-runtime --example own_loop` |
| [framebuffer.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-2d/examples/framebuffer.rs) | Showing a software-rendered image | `cargo run -p quasar-render-2d --features native --example framebuffer` |
| [sheet.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-pictures/examples/sheet.rs) | Packing pictures of different sizes into one sprite sheet | `cargo run -p quasar-pictures --example sheet -- OUT.png PICTURE...` |
| [with_2d.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-3d/examples/with_2d.rs) | 3D and 2D in one frame, with your own window loop | `cargo run -p quasar-render-3d --example with_2d` |
| [net_duel.rs](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-net/examples/net_duel.rs) | Two players over the network, without the ECS | `cargo run -p quasar-net --example net_duel` |

Other crates have examples of their own in their `examples` folder.
