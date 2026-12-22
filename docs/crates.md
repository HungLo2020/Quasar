# Crates

Every crate is usable on its own: depend on the ones a game needs, or on the
`quasar` umbrella crate for the integrated engine layer, which turns each
subsystem on with a feature of the same name (`full` enables everything).
The crate link opens its source and README on GitHub; the guide is the
wiki page that explains how to use it.

## Engine layer

| Crate | What it is for | Guide |
|---|---|---|
| [`quasar`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar) | Umbrella crate: runtime and ECS always, every other crate behind a feature | [Engine layer](engine-layer.md) |
| [`quasar-runtime`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-runtime) | App builder, plugins, standard schedules, simulation clock, run modes and roles | [Engine layer](engine-layer.md) |
| [`quasar-ecs`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-ecs) | ECS facade over standalone `bevy_ecs` with ordered entity lists, game IDs, fixed-slot pools and game states | [ECS benchmark](benchmarks/ecs.md) |
| [`quasar-ecs-macros`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-ecs-macros) | Derive macros behind `quasar-ecs`; use them through `quasar-ecs` or `quasar` | - |
| [`quasar-world`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-world) | Levels, cells, tickets, budgeted deterministic streaming and cell persistence | [World model](world.md) |
| [`quasar-voxel-world`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-voxel-world) | Voxel backend for the world model: section policies, configurable light (colour channels, any sky direction, per-side blocking), generation pipeline, running block worlds with edits and undo, and saving and sharing moving grids | [Block worlds](block-worlds.md), [moving grids](moving-grids.md), [voxel backend](voxel-world.md) |
| [`quasar-brush`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-brush) | Brush world backend: convex brushes, box traces, cells and portals, JSON maps | [Brush backend](brush.md) |
| [`quasar-components`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-components) | Transforms with hierarchy, levels, what entities look like, tile maps, block worlds, sprite sheets, particles, fog and colours, agents, items, building pieces, physics, sound and on-screen UI as data, small behaviours in an exact order, spatial sections, replication data, save/load | [Game components](components.md) |
| [`quasar-scene`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-scene) | Versioned scene documents, prefabs, migrations and deterministic JSON | [Scenes](scenes.md) |
| [`quasar-reflect`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-reflect) | Read and write registered components and resources by name and field path | - |
| [`quasar-render-graph`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-render-graph) | Frame composer: features draw from an extracted snapshot, optional submit thread | [Frame composer](render-graph.md) |
| [`quasar-replicate`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-replicate) | Client/server networking with ECS replication, prediction and lag compensation | [Networking](networking.md) |
| [`quasar-systems`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-systems) | Goes from scene to scene, saves games, lets friends join, reads objects, blocks and other lists from files, compares two versions of a game, and makes the physics, pathfinding, tile map, particle, block world, sound and on-screen UI components work, on `quasar-physics`, `quasar-nav`, `quasar-tilemap`, `quasar-audio` and `quasar-ui` | [Game components](components.md) |
| [`quasar-script`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-script) | Hosted script VMs run as a budgeted tick step, with GSC-style threads | [Scripting](scripting.md) |
| [`quasar-tools`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-tools) | Cvars, console commands and a JSON-lines remote-control API | [Console, cvars and remote control](tools.md) |
| [`quasar-test`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-test) | Parity harness: scripted input, lock-step stepping, golden images, state diffs | [Engine fixtures](engine-fixtures.md) |
| [`quasar-editor`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-editor) | Optional editor a game builds as its own binary (`cargo editor`) | [Editor](editor.md) |
| [`quasar-bridge`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-bridge) | Transitional bridges for games moving onto the engine layer | [Bridges](bridges.md) |

## Foundations

| Crate | What it is for | Guide |
|---|---|---|
| [`quasar-core`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-core) | Fixed-step timing, viewport and scaling math, seeded deterministic `Rng` | [Fixed-step timing](timing.md) |
| [`quasar-math`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-math) | glam re-export with Quasar's coordinate conventions and projection helpers | - |
| [`quasar-app`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-app) | Optional winit/headless lifecycle runner with explicit phases | [App runner](app-runner.md) |
| [`quasar-config`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-config) | Typed TOML/JSON settings, env/CLI precedence, migrations, content tables | [Configuration](configuration.md) |
| [`quasar-storage`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-storage) | Basalt v1 paths, standard per-user program folders, atomic JSON persistence, save slots and safe saving of the user's files | [Desktop programs](desktop-programs.md#saving-the-persons-files) |
| [`quasar-desktop`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-desktop) | Dark/light, accent colour and fonts from the desktop, its own file pickers, and one running copy | [Desktop programs](desktop-programs.md) |
| [`quasar-pictures`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-pictures) | Many pictures from files, loaded and shrunk in the background within a memory limit | [Desktop programs](desktop-programs.md#pictures-from-files) |
| [`quasar-document`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-document) | A text editor without a window: text, undo, cursors, commands, search, folding, wrapping and encodings | [Text editors](text-editors.md) |
| [`quasar-syntax`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-syntax) | Syntax colours for texts that are being edited, worked out in the background; about 200 languages as an option | [Text editors](text-editors.md) |
| [`quasar-lsp`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-lsp) | A language server client: completion, problems, hover, definitions, rename, formatting | [Text editors](text-editors.md) |
| [`quasar-terminal`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-terminal) | A shell or program in a terminal, as cells to draw and text to read | [Text editors](text-editors.md) |
| [`quasar-process`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-process) | Runs other programs: found safely, with live output, a time limit and cancelling, and stopped with everything they started | [Desktop programs](desktop-programs.md#running-other-programs) |
| [`quasar-assets`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-assets) | Virtual paths, mounts, stacked packs and mods, typed loaders, dependency graphs, cache, hot reload, glTF | [Asset management](asset-management.md) |
| [`quasar-diagnostics`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-diagnostics) | Structured logs, spans, counters and optional CPU frame timing | [Diagnostics](diagnostics.md) |
| [`quasar-jobs`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-jobs) | Bounded worker pool with progress, cancellation, dependencies, priorities and a deterministic mode | [Background jobs](jobs.md) |
| [`quasar-memory`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-memory) | Generational pools, epoch arenas, scratch vectors, budgets, counting allocator | [Memory tools](memory.md) |
| [`quasar-profile`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-profile) | Bounded CPU/GPU frame, upload and renderer profiling | [Graphics profiling](profiling.md) |
| [`quasar-sim`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-sim) | Fixed-step coordination, journals, snapshots and replay verification | [Simulation](simulation.md) |
| [`quasar-net`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-net) | Peer-to-peer lockstep and rollback input sync for `quasar-sim` games | [Networking](networking.md) |

## Input, windows and audio

| Crate | What it is for | Guide |
|---|---|---|
| [`quasar-input`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-input) | Keyboard, mouse and gamepad state, actions, bindings, hotplug, vibration and prompts | [Controller input](controller-input.md) |
| [`quasar-window`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-window) | Native windows, desktop identity, fullscreen, DPI, cursor capture and pointer shapes | [Window identity](window-identity.md) |
| [`quasar-audio`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-audio) | WAV/Ogg decoding (MP3, FLAC and AAC as features), deterministic mixing, buses, spatial audio, HRTF, surround, streaming | [Audio audit](history/audio-audit.md) |

## Rendering and UI

| Crate | What it is for | Guide |
|---|---|---|
| [`vulkanic-gal`](https://github.com/HungLo2020/Quasar/tree/main/crates/vulkanic-gal) | Thin re-export of upstream wgpu, so games never import wgpu directly | [Architecture](architecture.md) |
| [`quasar-frame`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-frame) | Recording transactions, target caching, acquire/present and offscreen renders | [Render submission](render-submission.md) |
| [`quasar-render-2d`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-render-2d) | Instanced quads, sprites, atlases, bitmap text, cameras and clipping | [Indexed 2D rendering](retro-rendering.md) |
| [`quasar-render-3d`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-render-3d) | Meshes, lighting, materials, shadows, transparency, post effects, particles, record batches, models with your own shader | [3D lighting](lighting-3d.md) |
| [`quasar-tilemap`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-tilemap) | Versioned and Tiled maps, tile queries, tiles that pick their own edges, chunks of big worlds, atlases, animation and culled draw lists | [Big 2D worlds](tile-worlds.md), [Indexed 2D rendering](retro-rendering.md) |
| [`quasar-text`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-text) | Fonts, shaping, bidi, wrapping, caret/selection and glyph atlases | [Text](text.md) |
| [`quasar-text-view`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-text-view) | What a text editor shows: huge files, any font and script, wrapping, folding, several cursors, input methods | [Text editors](text-editors.md#showing-the-text) |
| [`quasar-ui`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-ui) | Retained menus and HUDs: layout, focus, themes, localisation, controls screen | [UI](ui.md) |
| [`quasar-icons`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-icons) | Named SVG icons, built in or a program's own, drawn at any pixel size | [Desktop programs](desktop-programs.md#icons) |

## Gameplay systems

| Crate | What it is for | Guide |
|---|---|---|
| [`quasar-spatial`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-spatial) | 2D/3D geometry and a deterministic spatial-hash index | [Spatial indexing](spatial.md) |
| [`quasar-physics`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-physics) | Optional Rapier integration: collision worlds, dynamics, filters, events | [Physics](physics.md) |
| [`quasar-animation`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-animation) | Clips, tracks, blending, events and layered state machines | [Animation](animation.md) |
| [`quasar-liquid`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-liquid) | Liquids that flow in any grid of cells, for tiles and voxels | [Big 2D worlds](tile-worlds.md#water-lava-and-honey) |
| [`quasar-terrain`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-terrain) | Smooth landscapes: heights, kinds of ground, digging and painting, plants that grow by rules | [Outdoor worlds](outdoor-worlds.md) |
| [`quasar-machines`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-machines) | Machines, belts, power and pipes that work on while nobody looks | [Machines](machines.md) |
| [`quasar-nav`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-nav) | A*/Dijkstra, grids, flow fields and navmesh paths | [Navigation](nav.md) |

## Voxels

| Crate | What it is for | Guide |
|---|---|---|
| [`quasar-voxel`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-voxel) | Voxel chunks, storage policies, block catalogs, edits, raycasts, propagation | [Voxels](voxel.md) |
| [`quasar-voxel-mesh`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-voxel-mesh) | Culled, greedy and Surface Nets meshing with compact GPU formats | [Voxels](voxel.md) |
| [`quasar-voxel-view`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-voxel-view) | Visibility traversal, streaming, LOD and indirect draw lists | [Voxels](voxel.md) |
| [`quasar-render-voxel`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-render-voxel) | wgpu voxel renderer with GPU culling and multi-draw indirect | [Voxels](voxel.md) |

`quasar-workspace-checks` is test-only: it enforces workspace-wide rules such
as keeping wgpu and `bevy_ecs` behind their facades.
