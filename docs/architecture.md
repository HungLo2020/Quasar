# Architecture

Quasar has two layers. At the bottom are libraries: physics, rendering, voxels,
audio, UI, networking and so on. Each does one job and works without an ECS. On
top is the engine: an app with schedules, components and scenes that calls those
libraries for you, a standard renderer, and the editor.

```text
your game            components, systems, scene files
quasar               one dependency with a feature per part
engine               quasar-runtime, -ecs, -components, -systems, -scene,
                     -render-standard, -editor
libraries            quasar-physics, -render-3d, -render-2d, -voxel, -audio, -ui,
                     -nav, -animation, -assets, -input, ...
third party          wgpu, winit, Rapier, bevy_ecs, glam
```

Dependencies only point down. Most games use the engine layer. A game that
already has its own loop and data can use single libraries, or drive the
runtime from its loop ([Apps and schedules](runtime.md)). [Crates](crates.md)
lists them all.

## Does it belong here?

Quasar is a general engine. Before building anything, including a fix or
feature that a game asked for, answer two questions in the issue or the commit:

1. **Does it belong in a general engine?** Things that many kinds of games share
   do: bodies, light, sound, paths, saves. The rules of one kind of game don't:
   recipes, inventories, build modes, one game's level format. Those go in the
   game or an example. If a game only needs a hook or a setting to do the job
   itself, add that and no more.
2. **What is the smallest clean and fast form?** One implementation, named after
   what it does and not after the game that asked. If only some games need it,
   put it behind a feature that is off by default. Don't add things because
   they might be useful later.

If the answer to the first question is no, don't build it here, however small it
is. The same questions decide whether existing code stays.

## Two ways to use a feature, one implementation

Libraries do the work. Components are the recommended way to use them, because
scenes, the editor, saves and multiplayer all build on components. Two rules
keep this from turning into two engines:

1. **A feature is written once, in a library, and the component calls it.** The
   component holds settings. Its system copies values in and out, decides what
   to run and when, and reports events. Rules, math and algorithms belong in the
   library, where a game without entities can use them too.
2. **What a library gains, its component gains in the same release.** If the
   component shouldn't have it, the issue or the commit says why.

For example, `quasar_physics::vehicle3::Vehicle` computes suspension, grip and
steering. The `Vehicle` component in `quasar-components` holds the settings, and
the physics systems in `quasar-systems` pass them on.

Things that only make sense with entities, such as the scene tree, `Persistent`
and replicated components, live in the engine layer alone.

### Libraries and their components

Every new crate and every new component gets a place in this table. A test in
`quasar-workspace-checks` fails without one. The last column is work that still
has to move into the library, not a pattern to follow.

| Library | Components that use it | Only in the library | Still in the component |
|---|---|---|---|
| `quasar-physics` | `Body`, `Velocity`, `Force`, `Collider`, `Touching`, `Joint`, `Character`, `CharacterState`, `Vehicle`, `VehicleState`, `Wheel`, `WheelState`, `Seat`, `Sitting` | Raw Rapier handles, snapshots, smooth voxel ground | |
| `quasar-nav` | `Agent`, `AgentState` | Navigation meshes, flow fields | |
| `quasar-animation` | `Animation`, `AnimationState`, `AnimationLayers`, `AnimationEvents`, `Animator`, `AnimatorState`, `OnBone` | State machines in every layer, clips for arbitrary values | |
| `quasar-audio` | `Sound`, `SoundState`, `SoundListener` | Limiter, HRTF, random variation | |
| `quasar-render-3d` | `Mesh`, `Material`, `Light`, `Lighting3d`, `BouncedLight`, `ReflectionProbe`, `Look`, `ShaderPack`, `Sprite`, `Text`, `Camera` | Decals, volumetric fog, instanced props | |
| `quasar-render-2d` | `Lighting2d`, `Light2d`, `BlocksLight` | Canvas, palettes, masks | |
| `quasar-terrain` | `Terrain`, `Foliage`, `LoosePlant` | | |
| `quasar-tilemap` | `TileMap`, `TileWorld`, `TileViewer` | | |
| `quasar-outdoors` | `Sky`, `Weather`, `WeatherNow`, `Water` | | |
| `quasar-particles` | `Particles` | | |
| `quasar-liquid` | `InLiquid`, `Floats`; liquid tiles | Liquid in voxels | |
| `quasar-voxel`, `quasar-voxel-mesh`, `quasar-voxel-view`, `quasar-voxel-world`, `quasar-render-voxel` | `VoxelWorld`, `VoxelViewer`, `VoxelOutline` | Smooth terrain, beveled blocks | Some lighting rules |
| `quasar-ui` | `UiPlace`, `UiPanel`, `UiLabel`, `UiButton`, `UiPicture`, `UiBar`, `UiSlider`, `UiToggle`, `UiTextBox`, `UiChoice`, `UiTip`, `UiEffect`, `UiSlot`, `UiSlots`, `UiStacks` | Localization, controls screen, docking, console | |
| `quasar-replicate`, `quasar-net` | `Shared`, `Owner`, `Mine`, `Replica`, `PlayerId`, `EachPlayer`, `Elsewhere`, `SeenByOthers` | Byte streams, lockstep, exact prediction | |
| `quasar-storage`, `quasar-world` | `Persistent`, `Resting`, `Rests`, `KeepsAwake` | | |
| `quasar-assets` | Every component that names a file | Typed loaders with handles and memory budgets, bundles, streaming | |

These components belong to the engine layer itself and have no library under them: `Transform`,
`GlobalTransform`, `WorldPosition`, `Synced`, `MovingOrigin`, `Motion`, `Level`, `InLevel`, `Kind`,
`Turn`, `Dice`, `Hidden`, `OutOfSight`, `FollowCamera`, `ChaseCamera` and `DayTime`.

These crates are called from code and have no component: `quasar-app`, `quasar-config`,
`quasar-core`, `quasar-desktop`, `quasar-diagnostics`, `quasar-document`, `quasar-frame`,
`quasar-icons`, `quasar-input`, `quasar-jobs`, `quasar-lsp`, `quasar-math`, `quasar-memory`,
`quasar-pictures`, `quasar-process`, `quasar-profile`, `quasar-sim`,
`quasar-spatial`, `quasar-syntax`, `quasar-terminal`, `quasar-text`, `quasar-text-view`,
`quasar-window` and `vulkanic-gal`.

## Rules for code

- **wgpu and `bevy_ecs` stay behind one crate each**, `vulkanic-gal` and
  `quasar-ecs`. Everything else, games included, imports them from there, so a
  version bump happens in one place. A test enforces this.
- **Files go through `AssetFiles`.** Nothing above `quasar-assets` opens an asset
  by its path on disk. That is what makes packs, mods and single-file games work.
- **Simulation doesn't depend on frame rate.** Game rules run in fixed ticks, and
  rendering reads a snapshot. Given the same inputs, a tick must produce the
  same result, so don't iterate a `HashMap` or read the clock in one.
- **Everything runs headless.** Every system must work without a window, GPU or
  sound card, so that tests and servers can run it.
- **The editor stays optional.** Whatever it does to a project is a named action
  that scripts can call, it saves only readable text, and a shipped game never
  compiles it.
- **Use the shared math types.** Public APIs take the glam types from
  `quasar-math`. Plain arrays are for GPU structs, file formats and the few
  crates without a math dependency. When two crates must each have their own
  type for the same idea, the crate that sees both provides `From` conversions.

## Coordinates and units

Quasar is right-handed with Y up. +X points right and cameras look down -Z.
Matrices are column-major, and clip-space depth goes from 0 to 1. Screen
coordinates start at the top left with Y down. Components take angles in
degrees; the math and library APIs use radians unless their documentation says
otherwise. In 3D, one unit is meant to be one meter: default gravity is 9.81
units/s².
