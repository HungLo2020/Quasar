# Crates

A game normally depends on `quasar` alone and turns on the parts it uses as
features:

```toml
quasar = { git = "https://github.com/HungLo2020/Quasar", tag = "vX.Y.Z", features = ["render", "physics-3d", "sound"] }
```

[Game components](components.md) lists the features. Every library below can
also be a dependency of its own, without the engine. Quasar isn't on crates.io,
so use a git dependency and pin a
[release tag](https://github.com/HungLo2020/Quasar/releases).

## Engine

| Crate | What it does | Guide |
|---|---|---|
| [`quasar`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar) | One dependency for games. Every other crate is a feature of it | [Getting started](getting-started.md) |
| [`quasar-runtime`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-runtime) | App, plugins, schedules, clock, windowed and headless runs | [Apps and schedules](runtime.md) |
| [`quasar-ecs`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-ecs) | The ECS: `bevy_ecs`, plus ordered entity lists, stable game IDs and states | [Apps and schedules](runtime.md) |
| [`quasar-ecs-macros`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-ecs-macros) | The derive macros of `quasar-ecs` |  |
| [`quasar-components`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-components) | The built-in components, as plain data | [Game components](components.md) |
| [`quasar-systems`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-systems) | The systems behind the components: physics, sound, UI, saves, multiplayer and more | [Game components](components.md) |
| [`quasar-scene`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-scene) | Scene files, prefabs and migrations | [Scene files](scenes.md) |
| [`quasar-reflect`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-reflect) | Reads and writes components by name, for scenes, the editor and remote control | [Console and remote control](tools.md) |
| [`quasar-render-standard`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-render-standard) | The renderer for the built-in components | [The renderer](render-graph.md) |
| [`quasar-render-graph`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-render-graph) | Composes a frame from render passes, and runs shader packs | [The renderer](render-graph.md) |
| [`quasar-tools`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-tools) | Console variables, commands and remote control | [Console and remote control](tools.md) |
| [`quasar-test`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-test) | Test helpers: scripted input, golden images, comparing two versions of a game | [Replacing engine parts](exact-games.md) |
| [`quasar-editor`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-editor) | The editor, built into a binary of each game's own | [Editor](editor.md) |

## Graphics

| Crate | What it does | Guide |
|---|---|---|
| [`vulkanic-gal`](https://github.com/HungLo2020/Quasar/tree/main/crates/vulkanic-gal) | Re-exports wgpu, so that everything uses the same version | [3D renderer library](render-3d-library.md) |
| [`quasar-frame`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-frame) | GPU setup, window surfaces, offscreen rendering and GPU timing | [3D renderer library](render-3d-library.md) |
| [`quasar-render-2d`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-render-2d) | Batched sprites, shapes, text, palettes and 2D lights | [2D scenes](rendering-2d.md) |
| [`quasar-render-3d`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-render-3d) | Meshes, PBR materials, lights, shadows, particles and post-processing | [3D renderer library](render-3d-library.md) |
| [`quasar-shader-graph`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-shader-graph) | Shaders for materials made of nodes, as WGSL | [Material graphs](material-graphs.md) |
| [`quasar-particles`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-particles) | Particle effect definitions and simulation | [Particles](particles.md) |
| [`quasar-text`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-text) | Fonts, text shaping, layout and glyph atlases | [Text](text.md) |
| [`quasar-ui`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-ui) | Retained UI: layout, widgets, focus, themes, docking, localization, lists, trees and inspectors | [UI library](ui.md), [Lists and trees](ui-data.md) |
| [`quasar-icons`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-icons) | SVG icons rendered at any size | [Desktop programs](desktop-programs.md) |
| [`quasar-pictures`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-pictures) | Loads and downsizes many images in the background, packs them into one sheet, and reads packed textures | [Desktop programs](desktop-programs.md), [2D scenes](rendering-2d.md#one-sheet-from-many-pictures) |
| [`quasar-profile`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-profile) | CPU and GPU frame timing | [Profiling](profiling.md) |

## Simulation and gameplay

| Crate | What it does | Guide |
|---|---|---|
| [`quasar-physics`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-physics) | Rapier integration, characters, vehicles, voxel colliders | [Physics](physics.md) |
| [`quasar-nav`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-nav) | A*, flow fields, navmesh paths and agent steering | [Pathfinding](nav.md) |
| [`quasar-decide`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-decide) | Behaviour trees and choosing by score | [Behaviour trees](behaviour-trees.md) |
| [`quasar-animation`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-animation) | Clips, blending, state machines and inverse kinematics | [Animation](animation.md) |
| [`quasar-audio`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-audio) | Decoding, mixing, spatial audio and streaming | [Audio](audio.md) |
| [`quasar-spatial`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-spatial) | AABBs, rays, frustums and a spatial hash | [Spatial queries](spatial.md) |
| [`quasar-sim`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-sim) | Fixed-step simulation with journals, snapshots and replays | [Deterministic simulation](simulation.md) |
| [`quasar-net`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-net) | Peer-to-peer lockstep and rollback for `quasar-sim` | [Networking](networking.md) |
| [`quasar-replicate`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-replicate) | Client/server networking with prediction and lag compensation, TCP and WebSocket servers | [Networking](networking.md) |
| [`quasar-http`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-http) | Downloads over HTTP and HTTPS | [Networking](networking.md#downloads) |
| [`quasar-tls`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-tls) | Encryption for any byte stream | [Networking](networking.md#encrypted-streams) |

## Worlds

| Crate | What it does | Guide |
|---|---|---|
| [`quasar-voxel`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-voxel) | Voxel chunks, block catalogs, edits, raycasts and light propagation | [Voxel library](voxel.md) |
| [`quasar-voxel-mesh`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-voxel-mesh) | Turns voxels into meshes: block models, greedy and Surface Nets | [Voxel library](voxel.md) |
| [`quasar-voxel-view`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-voxel-view) | Chunk visibility, streaming, LOD and GPU memory | [Voxel library](voxel.md) |
| [`quasar-render-voxel`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-render-voxel) | Draws voxel meshes with GPU culling | [Voxel library](voxel.md) |
| [`quasar-voxel-world`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-voxel-world) | Lighting, terrain generation and complete running block worlds | [Block worlds](block-worlds.md) |
| [`quasar-world`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-world) | Decides which parts of a large world to load, and saves them | [World streaming](world.md) |
| [`quasar-tilemap`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-tilemap) | Tile maps, Tiled import, autotiles and chunked 2D worlds | [Tile worlds](tile-worlds.md) |
| [`quasar-liquid`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-liquid) | Flowing liquids on any grid | [Tile worlds](tile-worlds.md) |
| [`quasar-terrain`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-terrain) | Heightfield terrain, digging, painting and plant placement | [Outdoor worlds](outdoor-worlds.md) |
| [`quasar-outdoors`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-outdoors) | Sky, clouds, rain and waves | [Outdoor worlds](outdoor-worlds.md) |

## Foundations

| Crate | What it does | Guide |
|---|---|---|
| [`quasar-core`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-core) | Fixed timestep, seeded random numbers, noise, camera shake | [App runner](app-runner.md) |
| [`quasar-math`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-math) | glam, with Quasar's coordinate conventions, projection helpers, and aiming | [Architecture](architecture.md), [Aiming](aiming.md) |
| [`quasar-app`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-app) | Window and game loop without the ECS | [App runner](app-runner.md) |
| [`quasar-window`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-window) | Windows, fullscreen, cursor and DPI | [Windows](windows.md) |
| [`quasar-input`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-input) | Keyboard, mouse and gamepads, with rebindable actions | [Input](input.md) |
| [`quasar-assets`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-assets) | Asset loading, packs, hot reload, glTF | [Assets](asset-management.md) |
| [`quasar-cook`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-cook) | Tool that prepares the assets of a finished game | [Cooking assets](cooking.md) |
| [`quasar-config`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-config) | Settings from files, environment and command line, and content tables | [Settings](configuration.md) |
| [`quasar-storage`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-storage) | Game and user folders, atomic saving, save slots | [Settings](configuration.md) |
| [`quasar-jobs`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-jobs) | Worker pool with priorities, dependencies and cancellation | [Background jobs](jobs.md) |
| [`quasar-memory`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-memory) | Pools, arenas, memory budgets and a counting allocator | [Memory tools](memory.md) |
| [`quasar-diagnostics`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-diagnostics) | Structured logging, spans and counters | [Logging](diagnostics.md) |

## Desktop programs

| Crate | What it does | Guide |
|---|---|---|
| [`quasar-desktop`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-desktop) | System theme and fonts, file dialogs, single instance | [Desktop programs](desktop-programs.md) |
| [`quasar-process`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-process) | Runs other programs, with live output and cancellation | [Desktop programs](desktop-programs.md) |
| [`quasar-document`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-document) | Text editing without a UI: undo, cursors, search, folding | [Text editors and terminals](text-editors.md) |
| [`quasar-text-view`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-text-view) | Draws and edits a `quasar-document` | [Text editors and terminals](text-editors.md) |
| [`quasar-syntax`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-syntax) | Syntax highlighting for text being edited | [Text editors and terminals](text-editors.md) |
| [`quasar-lsp`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-lsp) | Language server client | [Text editors and terminals](text-editors.md) |
| [`quasar-terminal`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-terminal) | Terminal emulator | [Text editors and terminals](text-editors.md) |

## Repository checks

[`quasar-workspace-checks`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-workspace-checks)
only holds tests for rules that apply to the whole workspace. It has no
dependencies, and no game crate depends on it. See
[Architecture](architecture.md#rules-for-code).
