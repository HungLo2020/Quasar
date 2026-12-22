# Quasar Wiki

Quasar is a modular Rust game engine. Games are ordinary Cargo projects that
depend on the Quasar crates they need, or on the optional integrated engine
layer (runtime, ECS, world, renderers, networking and editor) built on top of
them. This wiki explains how to use each part, the decisions behind it, and
what has been measured and verified.

Pages describe the current `main` branch unless they say otherwise. Records
under [History](history/index.md), [Benchmarks](benchmarks/index.md) and
[Measurements](measurements/index.md) describe the date and version they were
made on.

## Start here

- **Try it:** `cargo run -p pong`, `cargo run -p starfall` or
  `cargo run -p engine-hello` (the integrated engine layer in about 60 lines)
- **Start a game:** run `quasar-editor` for the launcher, or
  `quasar-editor new ~/games/my-game` (install and details in the
  [editor guide](editor.md#starting-a-project-the-launcher-and-new)); it
  makes a project from the
  [project template](https://github.com/HungLo2020/Quasar/tree/main/templates/game),
  or with `--kind 2d` a small 2D platform game to change into your own.
  `cargo run` runs the game and `cargo editor` opens its editor
- **Make one step by step:** [Your first 2D game](first-2d-game.md) goes from a
  new project to a finished program, mostly in the editor
- **Build a game:** [Game components](components.md) covers movement, shadows,
  animated models, physics, sound and the on-screen UI, in the editor, in
  scene files and from code. [Menus, scenes, levels and
  saves](whole-games.md) makes a whole game of it, and [Playing
  together](multiplayer.md) lets friends join.
  [Content in files](content.md) and
  [behaviours](behaviours.md) fill it
- **See examples:** the [examples](examples.md) page lists every example
  game and demo and what it shows
- **Pick crates:** the [crate directory](crates.md) says what each crate is for
  and links its guide
- **Understand the design:** [Architecture](architecture.md) and the
  [engine layer decision record](engine-layer.md)

## Guides by topic

**Engine layer:** [game components](components.md),
[menus, scenes, levels and saves](whole-games.md),
[playing together](multiplayer.md),
[content in files](content.md),
[behaviours](behaviours.md),
[swapping a part of a game that has to stay exact](exact-games.md),
[decision record](engine-layer.md),
[reference fixtures](engine-fixtures.md), [world model](world.md),
[scenes](scenes.md), [frame composer](render-graph.md),
[networking](networking.md), [scripting](scripting.md),
[console, cvars and remote control](tools.md), [editor](editor.md),
[bridges](bridges.md)

**Running a game:** [app runner](app-runner.md),
[desktop programs](desktop-programs.md),
[text editors and terminals](text-editors.md),
[adopting the app runner](app-adoption.md), [fixed-step timing](timing.md),
[background jobs](jobs.md), [memory tools](memory.md),
[configuration](configuration.md), [diagnostics](diagnostics.md),
[deterministic simulation and replay](simulation.md)

**Input and windows:** [controller input](controller-input.md),
[input edge hardening](input-hardening.md),
[desktop window identity](window-identity.md)

**Assets and content:** [asset management](asset-management.md),
[async assets and hot reload](async-assets.md),
[content registries and packs](content-packs.md)

**Rendering and UI:** [indexed 2D rendering and tilemaps](retro-rendering.md),
[instancing and visibility](render-submission.md),
[realistic materials and light](realistic-lighting.md),
[3D lighting and materials](lighting-3d.md), [shadows](shadows-3d.md),
[3D effects](effects-3d.md), [models](model-assets-3d.md),
[text](text.md), [UI](ui.md), [graphics profiling](profiling.md)

**Gameplay systems:** [outdoor worlds](outdoor-worlds.md), [big 2D worlds](tile-worlds.md), [physics](physics.md), [vehicles](vehicles.md), [machines](machines.md), [3D collision](collision-3d.md),
[spatial indexing](spatial.md), [navigation](nav.md),
[animation](animation.md)

**Voxels:** [block worlds](block-worlds.md), [moving grids](moving-grids.md), [the crates](voxel.md), [specification](voxel-spec.md),
[world-model backend](voxel-world.md), [brush backend](brush.md)

## Project records

- [Changelog](changelog/CHANGELOG.md): what changed in each release
- [Checks and releases](releasing.md): what CI runs and how a release is tagged
- [History](history/index.md): audits, migration guides and implementation reports
- [Benchmarks](benchmarks/index.md) and [Measurements](measurements/index.md)
- [Maintaining this wiki](wiki.md)

[Source code on GitHub](https://github.com/HungLo2020/Quasar)
