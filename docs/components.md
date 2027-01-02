# Game components

Quasar has components for meshes, sprites, physics bodies, sounds, UI and more. You
can put them on an entity in
a [scene file](scenes.md), in the [editor](editor.md) or in Rust, and the result
is the same.

This page lists them all, says how to turn them on, and covers the two that
nearly every entity uses: `Transform` and the parent it belongs to.

## Setup

A project made with `quasar-editor new` already has the usual features and
plugins. In a project of your own, pick the features you need:

```toml
[dependencies]
quasar = { git = "https://github.com/HungLo2020/Quasar", features = ["render", "physics-3d", "sound", "input"] }
```

and add the plugins that make the components work:

```rust
app.add_plugins((
    ComponentsPlugin,                // transforms, hierarchy, smooth movement
    StandardRenderPlugin::default(), // everything you can see, including the UI
    PhysicsPlugin::three_d(),        // or two_d(), with physics-2d
    SoundPlugin,
));
```

| Feature | Adds | Plugin |
|---|---|---|
| `render` | `Camera`, `Mesh`, `Light`, `Sprite`, `Text`, `Animation`, `Look`, realistic light and the UI | `StandardRenderPlugin` |
| `sprites`, `models`, `property-clips` | Animations of sprites, 3D models and other components on a server | with `render` |
| `physics-2d`, `physics-3d` | Bodies, colliders, characters, joints, seats, and a chase camera in 3D | `PhysicsPlugin` |
| `vehicles` | Cars and tanks (3D) | `PhysicsPlugin` |
| `navigation` | Pathfinding agents. Needs a physics feature | `NavigationPlugin` |
| `sound` | Sounds and music | `SoundPlugin` |
| `terrain` | Landscapes and plants | with `render` |
| `sky` | Sky, time of day, clouds, wind, rain and snow | with `render` |
| `water` | Seas, lakes, rivers | with `render` |
| `tilemap` | Tile maps and large tile worlds | with `render` |
| `lights-2d` | Light and shadow in 2D | with `render` |
| `particles` | Particle effects | with `render` |
| `voxel-world` | Block worlds | with `render` |
| `liquid` | Flowing water and lava in tile maps and blocks | none |
| `scene` | Changing scenes while the game runs | `ScenesPlugin` |
| `saves` | Saved games | `SavesPlugin` |
| `multiplayer` | Hosting and joining games | `MultiplayerPlugin` |
| `content` | Objects and blocks defined in data files | `ContentPlugin` |

"With `render`" means that `StandardRenderPlugin` adds the plugin for you. A
dedicated server has no renderer, so it adds the plugin itself: `TerrainPlugin`,
`SkyPlugin`, `WaterPlugin`, `TileMapPlugin`, `VoxelPlugin`, and `UiPlugin`,
`SpritePlugin`, `ModelPlugin` or `PropertyClipPlugin` if its scenes contain UI or
animations.

If a scene uses terrain, sky, water, tile maps, particles or 2D lighting and the
game was built without that feature, the renderer prints which one is missing.

## All components

Every component has default values for its fields, so you only write down what
is different. `cargo editor schema` prints all of them with their fields and
defaults as JSON.

| Topic | Components |
|---|---|
| [3D scenes](rendering-3d.md) | `Camera`, `CameraPicture`, `Mesh`, `Light`, `Text`, `Hidden`, `Look`, `ShaderPack`, `ChaseCamera` |
| [Realistic light](realistic-lighting.md) | `Material`, `Lighting3d`, `BouncedLight`, `ReflectionProbe` |
| [2D scenes](rendering-2d.md) | `Sprite`, `FollowCamera` |
| [Animation](animation.md) | `Animation`, `AnimationLayers`, `AnimationEvents`, `Animator`, `OnBone`, `MovesBone`, `RootMotion`, `Ragdoll`, `PropertyClips` |
| [Particles](particles.md) | `Particles` |
| [UI](game-ui.md) | `UiPlace`, `UiPanel`, `UiLabel`, `UiButton`, `UiPicture`, `UiBar`, `UiSlider`, `UiToggle`, `UiTextBox`, `UiChoice`, `UiDrag`, `UiDrop`, `UiTip`, `UiEffect` |
| [Audio](audio.md) | `Sound`, `SoundListener` |
| [Physics](physics.md) | `Body`, `Collider`, `Character`, `Velocity`, `Force`, `Joint`, `Tie`, `Seat` |
| [Vehicles](vehicles.md) | `Vehicle`, `Wheel`, `ChaseCamera` |
| [Aiming](aiming.md) | `AimMount`, `AimBarrel`, `AimAt`, `Aimed` |
| [Pathfinding](nav.md) | `Agent`, `NavLink` |
| [Tile worlds](tile-worlds.md) | `TileMap`, `TileWorld`, `TileViewer`, `Lighting2d`, `Light2d`, `BlocksLight`, `Floats` |
| [Outdoor worlds](outdoor-worlds.md) | `Terrain`, `Foliage`, `LoosePlant`, `Sky`, `DayTime`, `Atmosphere`, `Water`, `Floats` |
| [Block worlds](block-worlds.md), [moving voxel grids](moving-grids.md) | `VoxelWorld`, `VoxelViewer`, `VoxelOutline` |
| [Saved games](saves.md) | `Persistent` |
| [Scenes and levels](whole-games.md) | `Level`, `KeepsAwake`, `Keep`, `OnlyIn`, `WorldPosition`, `MovingOrigin` |
| [Content files](content.md) | `Kind` |
| [Behaviours](behaviours.md) | `Turn`, `Dice` |
| [Behaviour trees](behaviour-trees.md) | `BehaviourTree` |
| [Multiplayer](multiplayer.md) | `Shared`, `EachPlayer`, `Owner`, `SeenByOthers` |

The engine adds some more by itself, which your systems can read but shouldn't
write: `GlobalTransform`, `InLevel`, `CharacterState`, `AnimationState`,
`AgentState`, `Touching` and others. The page of each topic explains them.

What is drawn, such as a `Mesh`, `Sprite`, `Light` or `Camera`, gets a `Transform` if you
give it none.

## Your own components

A component is a Rust type. Register it, and scene files, saves, the editor and
the remote control can use it by its name:

```rust
use serde::{Deserialize, Serialize};

#[derive(Component, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Health {
    current: u32,
    max: u32,
}

app.register_component::<Health>();
app.world_mut().resource_mut::<TypeRegistry>().with_default::<Health>();
```

`with_default` gives the editor the values that a new one starts with.
`#[serde(default)]` lets a scene leave fields out.

What your game works out itself, such as a boss's current phase, can be read
from outside with [`--remote`](tools.md) too. Derive `Serialize` and call
`register_state::<BossPhase>()` on the `TypeRegistry`. Such a component can't be
written, and the editor doesn't offer it.

## Transforms and hierarchy

`Transform` is the position, rotation and scale of an entity. Positions are
right-handed with +Y up, and a camera or light points along -Z. In 2D, the world
is the XY plane. `rotation` is a quaternion, written `[x, y, z, w]` in a scene file.

```rust
let mast = Transform::from_xyz(0.0, 2.0, 0.0);
let camera = Transform::from_xyz(0.0, 5.0, 10.0).looking_at(Vec3::ZERO);
```

A `ChildOf` makes an entity part of another. Its `Transform` is then relative to
the parent, and it is despawned together with the parent:

```rust
let ship = commands.spawn(Transform::from_xyz(10.0, 0.0, 0.0)).id();
commands.spawn((ChildOf(ship), Transform::from_xyz(0.0, 2.0, 0.0), Mesh::default()));
```

In a scene file, that is the node's `parent`.

`GlobalTransform` is where the entity is in the world. It is updated after every
tick and before every frame is drawn. A system in `FixedTick` therefore sees the
value from the end of the last tick, also for something it has just moved or
spawned.

Transforms use 32-bit numbers, which become too coarse for smooth movement about
100,000 units from the origin. For larger worlds, see [very large
worlds](whole-games.md#very-large-worlds).

## Smooth movement

Systems in `FixedTick` run at a fixed rate, but the screen may refresh faster.
The renderer draws everything that a tick moved between its last two positions,
so movement looks smooth at any frame rate. Your systems always see the real
position.

This has three consequences:

- **Teleports** would be drawn as a fast slide. Call `jump` when you move
  something to a new place at once:

    ```rust
    fn respawn(mut players: Query<(&mut Transform, &mut Motion), With<Character>>) {
        for (mut transform, mut motion) in &mut players {
            transform.translation = Vec3::ZERO;
            motion.jump();
        }
    }
    ```

- **What a `Frame` system moves** is drawn exactly where it was put. Turn a
  first-person camera there, not in a tick, so that it follows the mouse without
  delay.
- **A `Frame` system that follows something** must use the position it is drawn
  at. `DrawnTransforms::get` returns it.

Insert `SmoothMotion(false)` to turn interpolation off. The tick rate is part of
the [clock](runtime.md#the-clock).

## Picture and sound formats

PNG pictures and WAV and Ogg Vorbis sounds always work. Each other format is a
feature, so a game only contains the decoders it uses:

| Feature | Files |
|---|---|
| `jpeg` | JPEG |
| `webp`, `gif`, `bmp` | That format, and JPEG. Of an animation, only the first picture |
| `mp3`, `flac` | That format, with its exact length |
| `aac` | AAC, alone or in an MP4 file (`.m4a`). It has a short silence at both ends, so don't use it for loops |

A file whose format is off gives an error that names the feature. The MP3, FLAC
and AAC decoders come from [Symphonia](https://github.com/pdeljanov/Symphonia),
which is licensed under the MPL 2.0.

## Without the plugins

The components are plain data in `quasar-components`, and the systems that act
on them are in `quasar-systems` and `quasar-render-standard`. Those systems call
libraries that don't need the ECS: `quasar-physics`, `quasar-audio`,
`quasar-ui`, `quasar-voxel` and so on. You can use one of these directly for
something the component doesn't offer, or without components at all. The topic
pages show how, and [Crates](crates.md) lists the libraries.
