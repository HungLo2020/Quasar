# Examples

Every example is an ordinary package in the workspace: run it with
`cargo run -p <package>`. Most also run headless (`--headless`) for tests and
screenshots; each README lists its options.

## Games and demos

| Example | Package | What it shows |
|---|---|---|
| [Pong](https://github.com/HungLo2020/Quasar/tree/main/examples/pong) | `pong` | The first consumer: 2D draw lists, desktop app, headless CLI, replays, rebindable controls and packaging |
| [Starfall](https://github.com/HungLo2020/Quasar/tree/main/examples/starfall) | `starfall` | Playable 3D reference game: shared 3D and 2D frame, jobs, assets, audio, replays, config, localised menus with a controls screen, profiling |
| [Tilequest](https://github.com/HungLo2020/Quasar/tree/main/examples/tilequest) | `tilequest` | Scrolling top-down quest on layered tile maps, collision, replays, indexed retro rendering |
| [Delve](https://github.com/HungLo2020/Quasar/tree/main/examples/delve) | `delve` | A 2D digging game in a generated world of 8,400 by 2,400 tiles: caves, torches and darkness, water and lava, ladders, and crawlers that find their way to you ([guide](tile-worlds.md)) |
| [Terra Nova](https://github.com/HungLo2020/Quasar/tree/main/examples/terra-nova) | `terra-nova` | A bare planet that turns green: land without an end, an alien sky with days and weather, a sea that rises, plants that grow, machines, rafts and a rover ([outdoor worlds](outdoor-worlds.md), [vehicles](vehicles.md)) |
| [Sunroom](https://github.com/HungLo2020/Quasar/tree/main/examples/sunroom) | `sunroom` | A small house to walk through, with metal, polished tiles, wood and plaster: light that bounces, mirrors that show the room, lamps and a shutter to work, and a key to turn off each part of the light ([guide](realistic-lighting.md)) |
| [Gearworks](https://github.com/HungLo2020/Quasar/tree/main/examples/gearworks) | `gearworks` | A 2D factory seen from above: drills, furnaces, belts and power that work on while nobody looks, and a benchmark with 50,000 machines ([how they work](https://github.com/HungLo2020/Quasar/blob/main/examples/gearworks/MACHINES.md)) |
| [Outpost](https://github.com/HungLo2020/Quasar/tree/main/examples/outpost) | `outpost` | A small 3D building game: gather, craft with an inventory, chest and hotbar, and snap floors, walls and doors together |
| [Cellar Key](https://github.com/HungLo2020/Quasar/tree/main/examples/cellar-key) | `cellar-key` | A tiny game that is whole: a menu, a loading bar, a pause, two scenes, a cellar that is a level of its own with a cat that walks in and out, saved games, and friends who join, in 400 lines ([guide](whole-games.md), [playing together](multiplayer.md)) |
| [Island Chase](https://github.com/HungLo2020/Quasar/tree/main/examples/island-chase) | `island-chase` | Tilequest's island as a scene file: tile map, pathfinding, particles and looks are [components](components.md), and the code has only the rules |
| [Falling Sand](https://github.com/HungLo2020/Quasar/tree/main/examples/falling-sand) | `falling-sand` | Cellular sand with Rapier 2D obstacles, spatial queries and retro menus |
| [Physics Playground](https://github.com/HungLo2020/Quasar/tree/main/examples/physics-playground) | `physics-playground` | First-person Rapier 3D: character control, blocks, triggers, raycasts, animated agents and navigation |
| [Nightwatch](https://github.com/HungLo2020/Quasar/tree/main/examples/nightwatch) | `nightwatch` | First-person zombie survival: shadows, normal maps, clustered lights, fog, animated models, navigation, networked bots |
| [Graveyard](https://github.com/HungLo2020/Quasar/tree/main/examples/graveyard) | `graveyard` | A walkable foggy night scene: height fog, lantern scattering, drifting mist and a cookie flashlight |
| [Voxel Blocks](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks) | `voxel-blocks`, `voxel-blocks-editor` | A block game made of scene files and Quasar's components ([how it is put together](block-worlds.md#putting-a-large-game-together)), with a menu, saved worlds, a second dimension, and an editor of its own; its blocks and creatures are [files](content.md) and act by [small behaviours](behaviours.md); MattMC-style defaults: streamed terrain, block models with AO, slabs, block and sky light, place/remove. Friends can [join](multiplayer.md) and build along. It is also the voxel stress test. `--showcase` adds coloured light (drawn through a custom vertex format), water that flows, plant variants, biomes in a coarse channel, layered far terrain and a rock arch made with the editor's sculpt brush; `--night` darkens the sky |
| [Voxel Drift](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-drift) | `voxel-drift` | Diggable smooth asteroid with LOD, ship grids that split into Rapier bodies, voxels and meshes on one HDR scene, and a walkable cube planet with per-position up (`G` or `--walk`) |

## Engine layer and editor

| Example | Package | What it shows |
|---|---|---|
| [Engine Hello](https://github.com/HungLo2020/Quasar/tree/main/examples/engine-hello) | `engine-hello` | The smallest game on the integrated engine layer, using only the `quasar` umbrella crate |
| [Editor Hello](https://github.com/HungLo2020/Quasar/tree/main/examples/editor-hello) | `editor-hello`, `editor-hello-editor` | The project template as a workspace member: the game and its own editor binary ([editor guide](editor.md)) |
| [Host-driven](https://github.com/HungLo2020/Quasar/tree/main/examples/host-driven) | `host-driven` | A legacy-style game that keeps its own loop and storage while driving Quasar's runtime ([bridges](bridges.md)) |

## Desktop programs

| Example | Package | What it shows |
|---|---|---|
| [Desktop Notes](https://github.com/HungLo2020/Quasar/tree/main/examples/desktop-notes) | `desktop-notes` | A notes program with menus, icons, file pickers, the desktop's look and fonts, and a window that uses no CPU while idle ([guide](desktop-programs.md)) |
| [Picture Shelf](https://github.com/HungLo2020/Quasar/tree/main/examples/picture-shelf) | `picture-shelf` | A thousand covers loaded while you scroll, and a long job with a progress bar and a cancel button ([guide](desktop-programs.md#pictures-from-files)) |

## Rendering, audio and harnesses

| Example | Package | What it shows |
|---|---|---|
| [Composition](https://github.com/HungLo2020/Quasar/tree/main/examples/composition) | `quasar-composition` | A 3D cube and 2D HUD on one caller-owned VulkanicGAL device and frame |
| [Framebuffer](https://github.com/HungLo2020/Quasar/tree/main/examples/framebuffer) | `framebuffer` | A CPU-drawn RGBA8 framebuffer presented through `quasar-render-2d` |
| [Audio](https://github.com/HungLo2020/Quasar/tree/main/examples/audio) | `audio-example` | Music, spatial effects, buses, procedural audio and offline WAV output without a sound device |
| [App Stress](https://github.com/HungLo2020/Quasar/tree/main/examples/app-stress) | `app-stress` | Internal harness for `quasar-app`'s phases, input, timing and lifecycle |
