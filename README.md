# Quasar

Composable Rust game infrastructure, with Pong as its first consumer. Games own
ordinary Cargo projects, their simulation, and their application loop. Each
Quasar crate can be used independently.

**Wiki:** <https://hunglo2020.github.io/Quasar/> is the searchable guide to
every crate and system, built from [`docs/`](docs/index.md); every example is
listed in [docs/examples.md](docs/examples.md). Preview it with
`python3 tools/run_wiki.py`; see [maintaining the wiki](docs/wiki.md) before
adding or moving a page.

```sh
cargo run -p pong
cargo run -p pong -- --two-player
```

Pong starts against the computer. **W/S** move the left paddle; **Up/Down** move
the right paddle in two-player mode. **Space** serves, **P/Escape** pauses,
**R** restarts, and **Q** quits. First to seven wins. **F11/Alt+Enter** toggles
fullscreen; **F2** changes filtering; **F3** changes fit/integer scaling.
Losing focus releases held input and pauses an active human-controlled match.

## What is implemented

| Crate | Responsibility | Depends on other Quasar crates |
|---|---|---|
| `quasar-input` | Portable keyboard/mouse/gamepad state, player routing, hotplug, deadzones/calibration, named actions, axes (keys or gamepad button pairs), chords, serializable bindings with conflict detection and default merging, active-device tracking across input states and per-family prompt names | None |
| `quasar-window` | Native windows, desktop identity, fullscreen, DPI, cursor capture, pointer shapes, native input adapter | quasar-input |
| `quasar-core` | Fixed-step timing, shared viewport/scaling math and a seeded, splittable deterministic `Rng` | None |
| `quasar-math` | Shared glam re-export (Vec/Quat/Mat4) with documented right-handed, Y-up, `[0,1]`-depth conventions plus look-at, projection, project/unproject/picking-ray, angle and model-forward (`yaw_rotation_for`, glTF +Z) helpers | None |
| `quasar-config` | Typed TOML/JSON settings, env/CLI precedence, validation, migrations, common arguments and validated content tables with cross-table references and reload-safe registries | Optional quasar-storage |
| `quasar-storage` | Basalt v1 paths, standard per-user program folders, atomic JSON persistence, save slots and safe saving of the user's files | None |
| `quasar-desktop` | Dark/light, accent colour and fonts from the desktop, its own file pickers, and one running copy | None |
| `quasar-pictures` | Many pictures from files, loaded and shrunk in the background within a memory limit | quasar-jobs |
| `quasar-document` | A text editor without a window: text, undo, cursors, commands, search, folding, wrapping and encodings | None |
| `quasar-syntax` | Syntax colours for texts that are being edited, worked out in the background; about 200 languages as an option | quasar-document |
| `quasar-lsp` | A language server client: completion, problems, hover, definitions, rename, formatting | quasar-document, quasar-process |
| `quasar-terminal` | A shell or program in a terminal, as cells to draw and text to read | quasar-process |
| `quasar-process` | Runs other programs: found safely, with live output, a time limit and cancelling, and stopped with everything they started | None |
| `quasar-icons` | Named SVG icons, built in or a program's own, drawn at any pixel size | None |
| `quasar-assets` | Validated virtual paths, mounts, stacked packs and mods (folders, zip files, hide rules), typed loaders (several named configurations per type), dependency graphs, schema checks, bounded cache, async worker, hot reload and glTF models with vertex colours and an opt-in node hierarchy, skins and animation channels | Optional quasar-storage (Basalt mounts), diagnostics and notify |
| `quasar-diagnostics` | Explicit structured logs, spans, counters, bounded failure diagnostics and optional CPU frame timing | None |
| `quasar-app` | Optional Cargo-native winit/headless lifecycle runner with explicit frame/fixed-tick/input/render phases and suspend/resume hooks | quasar-core, quasar-input, optional quasar-window |
| `quasar-jobs` | Optional bounded worker pool with progress reports, cancellation, dependencies, priorities, manual deterministic mode and metrics | None |
| `quasar-memory` | Generational pools, epoch arenas, reusable scratch vectors, named memory budgets and an opt-in counting allocator, with measured guidance on when std wins ([docs/memory.md](docs/memory.md)) | None |
| `quasar-profile` | Bounded CPU/GPU frame, upload, resource, synchronization and renderer profiling with p99 summaries | Optional quasar-frame |
| `quasar-spatial` | 2D/3D AABB/ray/plane/frustum geometry and a deterministic spatial-hash index, with no third-party dependencies | quasar-core |
| `quasar-physics` | Optional Rapier 0.36 integration: collision-only worlds, bounded fixed-step dynamics, filters, events and optional spatial indexes | Optional quasar-spatial |
| `quasar-animation` | Renderer-neutral clips/tracks/interpolation, playback, blending, events and layered state machines; optional sprite/serde adapters and a `model` adapter for glTF clips, skeletons and joint palettes | Optional quasar-render-2d |
| `quasar-nav` | Generic A*/Dijkstra, 2D/3D grids, dynamic costs/blocking, smoothing, many-to-goal distance/flow fields with incremental repair, optional tilemap/spatial/jobs adapters and built-in triangle navmesh paths | quasar-core; optional quasar-tilemap, spatial, jobs |
| `quasar-text` | Caller-owned TTF/OTF fonts (and installed ones, if asked), Harfrust shaping via cosmic-text, bidi/wrapping/alignment, caret/selection, glyph rasterization and cache-friendly CPU atlases | None |
| `quasar-text-view` | What a text editor shows: huge files, any font and script, wrapping, folding, several cursors, input methods | quasar-document, quasar-text, optional quasar-ui and quasar-render-2d |
| `quasar-ui` | Retained in-game menus/HUD: widget tree, stack/grid/absolute layout, DPI/safe areas, focus/modal scopes, text editing, word-wrapped labels, per-node styles, anchors, themes, localisation (string tables, fallback chains, formatting, pseudo-locale QA), a ready controls screen (rebind capture, conflicts, reset, persistence) and consumed-input reporting; optional input/render2d/config/text adapters | Optional quasar-input, quasar-render-2d, quasar-config, quasar-text |
| `quasar-sim` | Optional fixed-step coordination, deterministic journals, snapshots, replay verification and divergence reports | quasar-core, optional quasar-jobs |
| `quasar-net` | Peer-to-peer lockstep and rollback input synchronisation for `quasar-sim` games over UDP or an in-memory network, with redundant inputs, desync detection and confirmed-input journals | quasar-sim |
| `quasar-audio` | WAV/Ogg decode (MP3, FLAC and AAC as features), deterministic mixing, buses, spatial audio (pan laws, unspatialized stereo, per-speaker gains, HRTF), quad/5.1/7.1 output, gain ramps, a limiter, point/linear/cubic/Lagrange resampling, scheduling, streaming Ogg, offline WAV, deterministic per-play pitch/gain variation and output through PulseAudio/PipeWire, CPAL or a silent stand-in | Optional quasar-storage (settings) |
| `vulkanic-gal` | Minimal re-export of unmodified upstream wgpu | None |
| `quasar-render-2d` | Ordered instanced quads, sprites/atlases, per-quad blend modes (presets or custom factors), nearest/linear/sampler-parity filtering, bitmap text, optional shaped glyph-atlas pages, camera/transforms, fractional UI units, clipping, GPU readback, persistent software-framebuffer presentation | VulkanicGAL, quasar-core, quasar-frame; optional quasar-text |
| `quasar-tilemap` | Versioned/Tiled maps, indexed tile/object queries, tiles that pick their own edges, chunks of big worlds, liquids, PNG atlases, animation, culled draw lists and CLI | quasar-liquid; optional quasar-render-2d |
| `quasar-liquid` | Water, lava and honey in any grid of cells, 2D or 3D: they fall, spread, level out and rest | quasar-core |
| `quasar-terrain` | Smooth landscapes from a height picture or a function: kinds of ground, digging and painting, plants that grow by rules, and what to draw how finely | quasar-core, quasar-math |
| `quasar-machines` | Factories: machines with recipes, belts, power, batteries and pipes, tens of thousands of them, the same whether or not somebody looks | none |
| `quasar-render-3d` | Indexed meshes with optional vertex colours, transforms, legacy and opt-in per-pixel directional/point/spot lighting with world-space light clustering, distance fog, classic/unlit and normal-mapped materials, directional/spot shadows, CPU mesh primitives, picking/projection helpers, linear HDR scene targets, realistic metal and roughness with light from the sky, ambient occlusion and bounced light, sorted alpha/additive transparency (lit and normal-mapped), a bloom/tonemap/grade/vignette post chain, compute skinning and one-dispatch skinned crowds, GPU particles, record batches and indexed models drawn by game-written programs in the game's own vertex format, projected decals, screen-space outlines, optional instancing/frustum culling, model uploads and shared-GAL passes | VulkanicGAL |
| `quasar-frame` | Optional recording transactions, target caching, acquire/present/cancel, completion polling and one-call offscreen renders with optional PNG output | VulkanicGAL |
| `quasar-voxel` | Cubic voxel chunks (8³–64³) with runtime channel schemas (full or lower resolution, e.g. one biome per 4³), uniform/dense/paletted/nibble/sparse storage and exact palette policies, sourced volumes with edit deltas, `f64` grids and scenes, 24-orientation multi-cell block catalogs with partial-height (box) blocks, density brushes, DDA raycasts and sweeps, `f64` box clipping and box raycasts, fixed or per-position (planet) up, light-like propagation with game-defined links (over a volume channel or the game's own level storage), connectivity/splitting, deterministic codecs and a conformance harness | quasar-math, quasar-core; optional quasar-jobs |
| `quasar-voxel-mesh` | Policy-driven culled-model (position- and neighbour-aware models, per-cell emitters, per-vertex colours and game payloads, optional fractional and coloured shading), fluid surfaces, binary greedy and Surface Nets (with LOD seam skirts) extraction, heightfield and layered far-terrain meshers, 12/20/16-byte GPU formats with WGSL decoders, translucency sorters and a revision-aware remesh queue | quasar-voxel; optional quasar-jobs |
| `quasar-voxel-view` | Chunk connectivity and dense-grid visibility traversal (cave culling with policy-chosen exits, entry accumulation and seeds), far-terrain tile selection with ready-gated swaps, streaming planner, LOD selection and downsampling, GPU range/page allocation with deferred frees and wgpu-layout indirect draw lists (no wgpu types) | quasar-voxel, quasar-spatial |
| `quasar-render-voxel` | wgpu voxel renderer: paged arenas, vertex pulling, GPU frustum culling into multi-draw indirect, connectivity filters, sorted translucency, texture-array/triplanar materials, game-defined vertex formats (uploadable pre-encoded from meshing workers), face-direction groups skipped when they cannot face the camera, shader-pack geometry passes (`prepare_pass`), light per cell that changes without new geometry, render-3d lighting and shadow casting, outlines, and `HybridFrame` for ordering voxel and mesh passes on one scene | quasar-voxel-mesh, quasar-voxel-view, quasar-render-3d, quasar-frame |
| `examples/tilequest` | Scrolling top-down quest, layered maps, collision, replays and headless/native verification | Selected crates |
| `examples/delve` | 2D digging game in a generated world of 8,400 by 2,400 tiles: caves, darkness, water and lava, ladders, and crawlers that find their way to you | quasar (umbrella) |
| `examples/terra-nova` | A bare planet that turns green: land without an end, an alien sky with days and weather, a sea that rises, plants that grow, machines and rafts | quasar (umbrella) |
| `examples/sunroom` | A small house to walk through that shows realistic materials and light: bounced light, reflections, lamps and a shutter, and keys that turn off each part | quasar (umbrella) |
| `examples/gearworks` | 2D factory game seen from above: drills, furnaces, belts and power, and a benchmark with 50,000 machines | quasar (umbrella) |
| `examples/outpost` | Small 3D building game: gather and craft with a backpack, chest and hotbar, and snap floors, walls and doors together | quasar (umbrella) |
| `examples/cellar-key` | A tiny game that is whole: a menu, a loading bar, a pause, two scenes, a cellar that is a level of its own with a cat that walks in and out, saved games, and friends who join, in 400 lines | quasar (umbrella) |
| `examples/island-chase` | Small 2D game whose world is a scene file: tile map, a warden that hunts you around walls, campfire and moods as components, with only the rules in code | quasar (umbrella) |
| `examples/framebuffer` | CPU-rendered RGBA8 framebuffer presented through `quasar-render-2d`, with headless screenshots, window exercises and benchmarks | quasar-render-2d |
| `examples/audio` | Music, overlapping/spatial effects, buses, voice groups, procedural audio, offline WAV output and audio benchmarks | quasar-audio |
| `examples/desktop-notes` | A desktop program: menus, icons, file pickers, the desktop's look and fonts, and a window that sleeps | quasar-app, desktop, frame, icons, render-2d, storage, text, ui, window |
| `examples/picture-shelf` | A thousand covers loaded while you scroll, and a long job with a progress bar and a cancel button | quasar-app, frame, jobs, pictures, render-2d, storage, text, ui, window |
| `examples/pong` | Game rules, 2D draw lists, desktop application, headless CLI and replay | Selected crates |
| `examples/starfall` | Playable 3D reference game: shared 3D+2D frame, jobs/assets/audio, deterministic replay, config, localised in-game menus (English/Spanish) with a controls screen, sounds from validated content tables and profiling | quasar-app, input, sim, jobs, assets, diagnostics, audio, render-2d/3d, config, ui, profile |
| `examples/falling-sand` | Interactive cellular sand with Rapier 2D obstacles, dynamic ball, spatial queries and retro menus | quasar-app, input, physics, spatial, render-2d, ui, profile |
| `examples/physics-playground` | First-person Rapier 3D playground with character control, blocks, balls, triggers, raycasts, animated AI agents and navigation | quasar-app, input, physics, spatial, animation, nav, render-2d/3d, profile |
| `examples/nightwatch` | First-person zombie survival: directional/spotlight shadows, normal maps, clustered per-pixel 3D lights/materials, night fog, animated weapons/enemies, obstacle navigation, shared GAL world/weapon/HUD passes and independent headless simulation | Selected rendering/input/nav/audio crates; optional app runner |
| `examples/graveyard` | Walkable foggy night scene: height fog, lantern light scattering, drifting mist and a cookie flashlight | quasar-app, core, frame, input, render-3d, optional window |
| `examples/voxel-blocks` | A block game made of scene files and Quasar's components, with a menu, saved worlds, a second dimension, and an editor of its own; its blocks and creatures are readable files that packs can change; MattMC-style defaults: streamed 16³ terrain, per-block models with AO, native half-height slabs, block and sky light, cutout/translucent layers, connectivity culling, first-person place/remove and a hotbar; friends can join and build along; also a 20 Hz server, data packs and the voxel stress test (`budgets.json`). `--showcase` turns on coloured light through a custom vertex format, flowing water, plant variants, coarse-channel biomes, layered far terrain and a rock arch made with the editor's sculpt brush | voxel crates, quasar-app, input, jobs, render-2d |
| `examples/voxel-drift` | Space Engineers-style scene: diggable smooth asteroid with LOD and seam skirts, ship grids of oriented/multi-cell/sloped blocks that split into drifting Rapier bodies; voxels and meshes composed on one HDR scene with mining particles, scorch decals and an outlined drone; a walkable cube planet with radial up, sky light from every side and glowing tunnels, and a lander whose lamp and shadow move over the ground (`G` / `--walk`) | voxel crates, quasar-physics (`voxel`), quasar-app, input, jobs, render-2d/3d |
| `examples/app-stress` | Internal integration harness: frame/fixed phases, explicit input consumption, jobs/async assets, paused ticks, resize/fullscreen and deterministic headless hashes | quasar-app, input, jobs, render-2d, window |

Controller support lives in `quasar-input`: pure gamepad types, hotplug/player
routing, deadzones, calibration and combined keyboard/gamepad actions, plus an
optional `gilrs` adapter. See
[the input guide](crates/quasar-input/README.md). Generic asset paths, mounts,
typed loaders, dependency graphs and bounded caches live in
[`quasar-assets`](crates/quasar-assets/README.md); neither crate requires a
runner, editor or build tool. Optional observability uses the explicit,
feature-gated [`quasar-diagnostics`](docs/diagnostics.md) layer; async loading and
hot reload are documented in [async assets](docs/async-assets.md), timing policy
in [timing](docs/timing.md), the optional runner in [app runner](docs/app-runner.md), launchers and other tools in
[desktop programs](docs/desktop-programs.md),
[text editors and terminals](docs/text-editors.md),
its [migration guide from v0.2.11](docs/history/app-migration-v0.2.11.md) and
[adoption analysis](docs/app-adoption.md), background work in [jobs](docs/jobs.md), deterministic replay in
[simulation](docs/simulation.md), configuration in [configuration](docs/configuration.md),
graphics measurements in [profiling](docs/profiling.md), spatial indexing in
[spatial](docs/spatial.md), Rapier integration in [physics](docs/physics.md), reusable shape-aware FPS
collision in [3D collision](docs/collision-3d.md),
animation in [animation](docs/animation.md), navigation in [nav](docs/nav.md),
in-game menus/HUDs in [UI](docs/ui.md), fonts and shaped text in [text](docs/text.md),
putting a world of blocks into a game in [block worlds](docs/block-worlds.md), big 2D worlds with light, water and ladders in [big 2D worlds](docs/tile-worlds.md), landscapes, sky, weather, water and plants in [outdoor worlds](docs/outdoor-worlds.md), cars and rovers in [vehicles](docs/vehicles.md), factories in [machines](docs/machines.md), voxel storage, meshing and rendering in [voxels](docs/voxel.md) (design: [voxel spec](docs/voxel-spec.md)),
and edge/focus behavior in [input hardening](docs/input-hardening.md). New
human-editable configuration defaults to TOML with JSON compatibility; the
[Starfall](examples/starfall/README.md) reference game demonstrates the combined
stack, while [Falling Sand](examples/falling-sand/README.md) and the
[Physics Playground](examples/physics-playground/README.md) demonstrate spatial
indexing, Rapier 2D/3D and headless/native verification.

### Desktop window identity

`quasar-window` owns native identity and compositor hints so games do not need
private Xlib/XCB code. `GameWindow::create` keeps the existing `WindowConfig`
contract; `create_with_desktop` adds distinct X11 instance/class names and an
explicit opaque or transparent policy. X11 metadata is applied before graphics
initialization, and `GameWindow::process` keeps the physical-size opaque region
in sync with resize, DPI and fullscreen changes. Wayland uses the winit
application id; Windows and macOS do not acquire X11 dependencies. See
[desktop window identity](docs/window-identity.md) for the MissileCommand,
Jackal, BlackOps and MicroMages audit and migration matrix.

The desktop example submits a 640×400 logical canvas to `quasar-render-2d`,
which draws GPU quads and font atlas sprites through VulkanicGAL. It uses
native X11/Wayland on Linux; windows come from winit, which also covers
Windows and macOS. Graphics go through wgpu (behind VulkanicGAL), which picks
Vulkan or OpenGL ES on Linux, DirectX 12 or Vulkan on Windows and Metal on
macOS, so no extra driver bundle is needed there. Only Linux has been verified
so far: x86-64 is the verified architecture; Windows, macOS, arm64 and riscv64
remain unverified targets.

A scene is made of ready components: models with skeletons and animations,
lights with shadows, tile maps, particle effects, fog and bloom, physics bodies
and characters, agents that find their own way, sounds, and menus and scores on
the screen. They work the same from the editor, a scene file or
code: see [docs/components.md](docs/components.md). A game's objects and blocks can be
[readable files](docs/content.md) that packs change, objects can share
[small behaviours](docs/behaviours.md) that act in an exact order, and
any part can be replaced by a game's own, with a
[check](docs/exact-games.md) that names the first thing that is different.

Quasar has an optional editor, `quasar-editor`, built on `quasar-ui` with no
Qt/KDE/GTK dependency. A game project builds its own editor binary
(`cargo editor`; nothing to install) and the shipped game never compiles it.
It is never required: a project made entirely in it is plain Rust, JSON and
TOML that builds, runs and can be changed without it.
Everything the window does is a named action that the command line, remote
control, action scripts and an MCP server for AI agents can do too; play mode,
an asset browser, domain tools (tile maps, sprite sheets, particle effects, block worlds and structures
with sculpt, copy and stamp tools, brush maps,
animation clips) and plugins are included. Play runs the code you just wrote,
and projects share their builds, so another one like it opens in seconds. See [docs/editor.md](docs/editor.md),
or make [your first 2D game](docs/first-2d-game.md) step by step.
Controller support is available through `quasar-input`'s optional
`gilrs` backend and pure event API. Audio is provided by `quasar-audio`; see
[the audio audit and feature matrix](docs/history/audio-audit.md) and
[the implementation report](docs/history/audio-implementation-report.md).

## Integrated engine layer (optional)

Quasar is growing an optional integrated engine layer on top of the crates:
one runtime, ECS, world, renderers and networking that MattMC and Black Ops
will eventually run on in full. It is built and proven here first on two
reference fixtures. The decision record is [docs/engine-layer.md](docs/engine-layer.md),
the fixture gates are in [docs/engine-fixtures.md](docs/engine-fixtures.md) and
the ECS measurements in [docs/benchmarks/ecs.md](docs/benchmarks/ecs.md).

| Crate | Responsibility |
|---|---|
| `quasar-ecs` | Facade over standalone `bevy_ecs` (games never name it) with insertion-ordered entity lists, an entity-major ordered walk, never-recycled game IDs, fixed-slot pools and game states |
| `quasar` | Umbrella crate: runtime and ECS always, every other crate behind a feature of the same name (`full` for all); see `examples/engine-hello` |
| `quasar-runtime` | App builder, plugins, standard schedules (`Startup`, `Input`, `PreTick`/`FixedTick`/`PostTick` per tick, `Frame`, `Extract`, `Render`), parallel and ordered executors, a clock with freeze/step/sprint, roles and headless/windowed/host-driven run modes |
| `quasar-ecs-macros` | Derive macros behind `quasar-ecs` (`Component`, `Resource`, ...); use them through `quasar-ecs` or `quasar` |
| `quasar-world` | Shared world model: levels, cells, tickets with immediate or budgeted deferred distance propagation, budgeted deterministic streaming and pluggable cell persistence with a background worker ([docs/world.md](docs/world.md)) |
| `quasar-voxel-world` | Voxel backend for the world model: section policies, configurable light (levels, colour channels, a sky from any direction or none, blocks that stop light on some sides), light and shadows between the world and moving grids such as ships, a staged generation pipeline on the job pool, column codecs, a conformance kit ([docs/voxel-world.md](docs/voxel-world.md)), and whole block worlds that run: blocks from a file, loading, light, geometry, edits with undo ([docs/block-worlds.md](docs/block-worlds.md)) |
| `quasar-brush` | Brush world backend: convex brushes with Quake/Call of Duty-style box traces, cells and portals, static props, region streaming and a JSON map format ([docs/brush.md](docs/brush.md)) |
| `quasar-bridge` | Transitional bridges for games moving onto the engine layer one subsystem at a time (legacy storage adapters, remote queries, streaming audits); removed once MattMC and Black Ops have migrated ([docs/bridges.md](docs/bridges.md)) |
| `quasar-test` | Parity harness: scripted input, lock-step stepping, capture gates, golden images with differing-pixel reports, saved-state diffs and verify mode (also without an ECS) |
| `quasar-tools` | Typed cvars (flags, `+set`/env overrides), console commands and a JSON-lines remote-control API over a local socket ([docs/tools.md](docs/tools.md)) |
| `quasar-reflect` | Opt-in type registry: read and write registered components and resources by name and field path (`Mob.position.1`) as JSON, for inspectors, saves, scenes and remote control (`reflect.*` queries) |
| `quasar-scene` | Versioned scene documents: stable authoring IDs, hierarchy, components, asset references, prefabs with overrides, migrations, validation and deterministic JSON; `ecs` feature spawns and captures them ([docs/scenes.md](docs/scenes.md)) |
| `quasar-components` | Shared engine components: transforms with hierarchy propagation, levels and moving origins, what entities look like, tile maps, block worlds, sprite sheets, particles, fog and colours, agents, items, building pieces, physics, sound and on-screen UI as data ([guide](docs/components.md)), small behaviours that act in an exact order ([docs/behaviours.md](docs/behaviours.md)), spatial sections with ordered range queries, replication data (tracking rules, synched data, viewers) and save/load of registered components |
| `quasar-render-graph` | Frame composer: features draw from an immutable snapshot, on the caller's thread or a submit thread; data-defined post pipelines (shader packs), post passes from a game's own SPIR-V ([docs/render-graph.md](docs/render-graph.md)) |
| `quasar-replicate` | Client/server networking: connections with stages, reliable and unreliable channels over UDP, TCP or a simulated network, ECS replication with interest and budgets, prediction, lag compensation, listen mode, byte-stream connections for a game's own protocol (polled, or on a thread of their own) and in-process packet links ([docs/networking.md](docs/networking.md)) |
| `quasar-systems` | Goes from scene to scene, saves games, lets friends join, reads objects, blocks and other lists from files ([docs/content.md](docs/content.md)), compares two versions of a game ([docs/exact-games.md](docs/exact-games.md)), and makes the physics, pathfinding, tile map, particle, block world, sound and on-screen UI components work in a game, on top of `quasar-physics`, `quasar-nav`, `quasar-tilemap`, `quasar-voxel-world`, `quasar-audio` and `quasar-ui`, which stay usable without entities ([docs/components.md](docs/components.md)) |
| `quasar-script` | Hosted script VMs: a trait for content-script interpreters run as a budgeted tick step, with GSC-style threads (wait, waittill, notify, endon), natives, reflected fields, console and debugger hooks ([docs/scripting.md](docs/scripting.md)) |
| `quasar-editor` | Optional editor a game builds as its own binary (`cargo editor`): every change is a named, undoable action shared by the docked workbench window (scene tree, viewport with gizmos, inspector, assets, console, profiler; panels tear off into windows of their own), the command line, remote control and an MCP server for AI agents; play mode in process or as a separate process; plugins and domain tools ([docs/editor.md](docs/editor.md)) |
| `quasar-workspace-checks` | Test-only: workspace-wide architecture checks (wgpu and bevy_ecs only behind their facades; every crate documented here and covered by `tools/full_checks.py`) |

Deterministic mode (`quasar_runtime::determinism`) makes the tick schedules
ordered, adds seeded RNG streams and a math policy, and hashes registered
state every tick so two runs can be compared tick by tick.

```sh
cargo run -p engine-hello                      # the integrated path in 60 lines
cargo run -p cellar-key                        # a small whole game: menu, scenes, levels, saves, friends who join
cargo run --release -p terra-nova              # a bare planet that turns green
cargo run -p editor-hello-editor               # a game project's own editor (templates/game)
cargo run --release -p voxel-blocks-editor     # build in Voxel Blocks' world
cargo run -p quasar-runtime --example runtime-headless
```

Every crate above stays usable without this layer; a game can keep using
individual crates (the standalone path) exactly as before.

## Shared 3D and 2D rendering

Git tag `2.1` introduced caller-owned render state, shared targets and GPU textures,
bounded prepared-command lifetimes, and optional frame helpers. The current
release is `v0.2.75`, with workspace package versions set to `0.2.75`.
What changed in each release is in the [changelog](docs/changelog/CHANGELOG.md);
how releases are checked and tagged is in [docs/releasing.md](docs/releasing.md).
The published `v0.2.0` tag remains unchanged. Existing `Renderer2D` callers retain
their API and synchronous retirement by default; native targets are cached and
completion polling can be enabled with `set_frame_overlap(true)`.

```sh
cargo run -p quasar-composition
cargo run -p quasar-composition -- --frames 40 --exercise-window
cargo run -p quasar-composition -- --headless --screenshot /tmp/composition.png
```

See the [composition example](examples/composition/README.md),
[2D API](crates/quasar-render-2d/README.md),
[3D API](crates/quasar-render-3d/README.md), and
[optional frame helper](crates/quasar-frame/README.md) for ownership, cleanup,
GPU tests and reproducible synchronous/overlap measurements. Renderer crates
consume VulkanicGAL's public API. The windowed 2D presenter uses
`quasar-frame` for surface lifecycle; `RenderState2D` composition remains
usable directly on a caller-owned GAL.

### Graphics backend features

VulkanicGAL re-exports external upstream wgpu 30.0.1 without a private graphics
implementation. All GPU types retain upstream identity; other Quasar crates import
them through VulkanicGAL. Renderers use WGSL and native command buffers.
Defaults forward Vulkan, Metal, DX12 and GLES; select only needed backends:

```toml
quasar-render-2d = { path = "crates/quasar-render-2d", default-features = false, features = ["gpu", "vulkan"] }
quasar-render-3d = { path = "crates/quasar-render-3d", default-features = false, features = ["metal"] }
```

`WGPU_BACKEND=vulkan` (or `metal`, `dx12`, `gl`) and `WGPU_ADAPTER_NAME` select
adapters in the optional setup helpers. `Adapter::get_info()` reports actual
selection. `Gpu` exposes native instance, adapter, device and queue; applications
can record native work alongside both renderers. See the
[migration guide](docs/history/native-wgpu-migration.md) and
[VulkanicGAL README](crates/vulkanic-gal/README.md).
[Native validation and performance](docs/history/native-wgpu-validation.md) records the
workspace/GPU checks, paired baseline measurements and platform limitations.

For metal, reflections of the sky and light that bounces off walls as in the real world, add a component or two:
[Realistic materials and light](docs/realistic-lighting.md).

For opt-in per-pixel 3D lighting, classic/unlit materials and custom fragment
shaders, directional/spotlight shadows and normal maps, see
[3D lighting](docs/lighting-3d.md), [surface/shadow rendering](docs/shadows-3d.md) and the playable
[Nightwatch FPS example](examples/nightwatch/README.md). This path preserves
legacy rendering and requires no scene, ECS or application runner.
[Model assets and GPU uploads](docs/model-assets-3d.md) add optional glTF/GLB
loading and bundled authored Nightwatch models.
[Instancing, visibility and reusable benchmarks](docs/render-submission.md)
extend this path through optional configuration and diagnostics hooks.

## Software framebuffer presentation

`quasar-render-2d::FramebufferPresenter` presents a tightly packed RGBA8
software framebuffer through the same GPU quad pipeline, viewport math, and
surface lifecycle as native 2D rendering. The texture ID stays stable; updated pixels create an immutable native texture
generation, while unchanged frames reuse their generation. Fit/integer
scaling, nearest/linear filtering, letterboxing, resize, minimized-surface
deferral, and completion polling match `Renderer2D`. `write_png` and
`render_to_image` remain available for headless output.

```sh
cargo run -p framebuffer -- --frames 30 --exercise-window
cargo run -p framebuffer -- --headless --screenshot /tmp/framebuffer.png
cargo run -p framebuffer -- --frames 364 --benchmark /tmp/framebuffer-bench.json
```

For shared-device composition, `RenderState2D::create_dynamic_texture` and
`update_dynamic_texture` provide the same snapshot-preserving path without owning
a window, so software framebuffers can be drawn alongside 3D, native 2D, and
direct VulkanicGAL passes in one submission. See the
[framebuffer example](examples/framebuffer/README.md).

## Audio

`quasar-audio` is an independent, device-optional audio system: deterministic
sample-frame mixing, WAV/Ogg decoding, streaming Ogg, buses and voice groups,
priority/limit policies, spatial attenuation and pan, HRTF, surround output,
procedural sources, and an optional native backend (PulseAudio/PipeWire or CPAL). The same mixer renders offline PCM/WAV for tests and
benchmarks, so audio verification does not require speakers.

```sh
cargo run -p audio-example -- --offline /tmp/audio-example.wav
cargo run -p audio-example -- --devices
cargo run -p audio-example -- --play
```

See the [audio example](examples/audio/README.md), [audit and feature
matrix](docs/history/audio-audit.md), and [implementation
report](docs/history/audio-implementation-report.md).

## Configurable controls

Pong defines action names; `quasar-input` handles devices, bindings, and action
transitions. Export a preset, edit the keys/mouse buttons/chords/axes, and load it:

```sh
cargo run -p pong --no-default-features -- --write-default-bindings /tmp/pong-controls.json
cargo run -p pong --no-default-features -- --check-bindings /tmp/pong-controls.json
cargo run -p pong -- --bindings /tmp/pong-controls.json
```

Normal desktop runs load `data/config/shared/controls.json`, honoring
`BASALT_SHARED_CONFIG_DIR`. Missing controls initialize with defaults; invalid
or unsupported saved files are preserved while defaults are used. Explicit
presets fail on errors and apply only to that run. `--no-save` skips stored
controls; explicit presets are still honored. HUD hints show the first binding
for each action. Replay files store game actions, so rebinding physical controls
does not change recorded playback.

See [quasar-input's API and semantics](crates/quasar-input/README.md).

## Build and verify

Use a current stable Rust toolchain (minimum 1.95, because bevy_ecs 0.20 needs it; run `rustup update` if `rustc --version` is older). The initial
build uses upstream wgpu and WGSL without Shaderc or a C++ shader build.
On Debian/Ubuntu, useful development packages are `build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-0 libasound2-dev libwayland-dev
libx11-dev libxrandr-dev libxi-dev libxcursor-dev libvulkan-dev libudev-dev`. A Vulkan loader/driver and a desktop session are
needed to play; no standalone GLSL compiler is needed at runtime.
The check, benchmark and release scripts are listed in [tools/README.md](tools/README.md).

```sh
cargo fmt --all -- --check
cargo test --workspace --locked
cargo test -p quasar-audio --no-default-features --locked
cargo test -p quasar-text --features serde --locked
cargo run --release -p quasar-text --example text_benchmark
cargo test -p quasar-ui --features text-render2d --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo doc --workspace --no-deps --locked
python3 tools/verify_pong.py
```

Audio can be verified without a sound device:

```sh
cargo run -p audio-example -- --offline /tmp/audio-example.wav
cargo run -p audio-example -- --devices
cargo run -p audio-example -- --play   # requires a working output device
```

Imported OpenGL/GPU checks and the 2D renderer conformance tests are explicitly ignored in ordinary tests because
they require a graphics environment. Run the full suite with driver access, with an explicitly selected upstream backend:

```sh
cargo test --workspace --locked -- --include-ignored
WGPU_BACKEND=vulkan cargo test --workspace --all-features -- --include-ignored --test-threads=1
cargo run -p pong -- --autoplay --no-save --smoke-frames 30 --exercise-window
```

The native exercise changes size, enters/exits fullscreen, changes sampling,
and verifies that a zero-sized presentation surface defers rendering and then
recovers. It fails if the requested frames cannot be presented within 30 seconds.
Some other imported bootstrap checks tolerate absent GPU drivers; ordinary test
success alone does not establish native graphics correctness.

## Example games

Every example and what it shows is listed in [docs/examples.md](docs/examples.md).
[Pong](examples/pong/README.md), the default package, documents headless runs,
input recording and replay, and Basalt packaging.

See [architecture and extension guidance](docs/architecture.md) and
[VulkanicGAL provenance](crates/vulkanic-gal/UPSTREAM.md).

## Tilemaps and scrolling 2D game

```sh
cargo run -p tilequest
cargo run -p quasar-tilemap -- validate examples/tilequest/assets/island.tmj --assets
python tools/verify_tilemap.py
```

[Tilequest](examples/tilequest/README.md) exercises animated PNG atlases, flipped
sprites, ordered foreground/parallax layers, camera culling, collision properties
and object markers. [quasar-tilemap](crates/quasar-tilemap/README.md) provides the
versioned runtime format, supported Tiled JSON interchange, spatial queries,
conversion/edit/preview CLI and benchmarks. Its default drawing adapter creates
Canvas commands; native rendering remains a consumer of VulkanicGAL through
quasar-render-2d. Parsing and simulation also run without GPU/window dependencies.
Tile maps are edited in the editor with the `tilemap` domain tool (feature
`tilemap` of `quasar-editor`).

## License

Quasar is licensed under the MIT License. See [LICENSE](LICENSE).
VulkanicGAL no longer contains imported source (it re-exports wgpu from
crates.io); its history is in
[crates/vulkanic-gal/UPSTREAM.md](crates/vulkanic-gal/UPSTREAM.md).

The [indexed 2D and live tilemap guide](docs/retro-rendering.md) covers preloaded
atlases, palette animation, per-pixel priority and transactional incremental edits.
