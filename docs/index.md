# Quasar

Quasar is a game engine for Rust, for 2D and 3D games. A game is an ordinary
Cargo project: components and scene files describe the world, ECS systems hold
the rules, and an optional editor works on the same files you can edit by hand.

New here? Make a small game with [Getting started](getting-started.md), or [Your
first 2D game](first-2d-game.md) if you prefer to work in the editor. The
[examples](examples.md) are complete games to read and run.

**Choose a route:**

| Your goal | Start here |
| --- | --- |
| Make a game with the engine | [Game components](components.md), then [Apps and schedules](runtime.md) |
| Port a game with its own rules or data | [Replacing engine parts](exact-games.md), then [Architecture](architecture.md) |
| Look up a standalone library | [Crates](crates.md) |
| Make a desktop application | [Desktop programs](desktop-programs.md) and the [UI library](ui.md) |
| Build, test or contribute to Quasar itself | [Platforms and toolchains](getting-started.md#platforms-and-toolchains), [Checks and releases](releasing.md), [Writing documentation](wiki.md) |

## Making a game

- [Game components](components.md): what you can put on an entity, and how to turn it on
- [Apps and schedules](runtime.md): when your systems run, fixed ticks and frames, running headless
- [Scenes and levels](whole-games.md): menus, pausing, changing scenes, several places at once
- [Saved games](saves.md)
- [Scene files](scenes.md): the format, prefabs and validation
- [Content files](content.md): define objects and blocks in data, and let packs change them
- [Behaviours](behaviours.md): small reusable pieces of game logic
- [Behaviour trees](behaviour-trees.md): what computer-controlled characters do next
- [Multiplayer](multiplayer.md): host a game and let friends join

## Graphics

- [3D scenes](rendering-3d.md): models, lights, shadows, fog and post-processing
- [Realistic materials and light](realistic-lighting.md): PBR, bounced light, reflections
- [Shaders for materials](material-shaders.md): your own surfaces and moving vertices, in WGSL
- [Material graphs](material-graphs.md): the same, put together from blocks in the editor
- [2D scenes](rendering-2d.md): sprites, sprite sheets, cameras and drawing with code
- [Particles](particles.md)
- [The renderer](render-graph.md): how a frame is drawn, custom passes, shader packs
- [3D renderer library](render-3d-library.md): `quasar-render-3d` without components
- [Text](text.md) and fonts

## UI and audio

- [Game UI](game-ui.md): menus and HUDs made of components
- [UI library](ui.md): building UI in code with `quasar-ui`
- [Lists, trees and inspectors](ui-data.md): showing and editing a program's own data
- [Audio](audio.md)

## Worlds

- [Block worlds](block-worlds.md): voxel terrain and building
- [Moving voxel grids](moving-grids.md): ships and vehicles made of blocks
- [Custom voxel worlds](custom-voxel-worlds.md): your own terrain, loading and storage
- [Voxel library](voxel.md): the crates under block worlds
- [Voxel rendering](voxel-rendering.md): visibility, drawing, your own shaders
- [Outdoor worlds](outdoor-worlds.md): terrain, plants, sky, rain and water
- [Tile worlds](tile-worlds.md): tile maps, large 2D worlds, 2D light and liquids
- [World streaming](world.md): loading and saving parts of any large world

## Gameplay

- [Physics](physics.md) and [vehicles](vehicles.md)
- [Aiming](aiming.md): turrets and searchlights
- [Pathfinding](nav.md)
- [Animation](animation.md)
- [Spatial queries](spatial.md)
- [Networking](networking.md): client/server, prediction, lockstep and rollback,
  encrypted streams, WebSocket, downloads
- [Deterministic simulation](simulation.md): replays and snapshots

## Engine services

- [Input](input.md): keyboard, mouse, gamepads, rebinding
- [Windows](windows.md)
- [Assets](asset-management.md): loading, packs, hot reload
- [Cooking assets](cooking.md): making them load fast in the finished game
- [Settings](configuration.md): config files, environment and command line
- [Console and remote control](tools.md)
- [Background jobs](jobs.md), [memory tools](memory.md),
  [logging](diagnostics.md) and [profiling](profiling.md)
- [Replacing engine parts](exact-games.md)
- [App runner](app-runner.md): a window and game loop without the ECS

## Tools

- [Editor](editor.md)
- [Scripting the editor](editor-automation.md): from the command line, scripts and AI agents
- [Desktop programs](desktop-programs.md): launchers and tools made with Quasar
- [Text editors and terminals](text-editors.md)

## The project

- [What Quasar is, and what belongs in it](what-quasar-is.md): the goals, and how to decide whether a feature is built in
- [Architecture](architecture.md): how the crates fit together
- [Crates](crates.md): what each crate is for
- [Changelog](changelog/CHANGELOG.md)
- [Checks and releases](releasing.md)
- [Writing documentation](wiki.md)
