# quasar-systems

Makes the components of [`quasar-components`](../quasar-components/README.md)
work: it moves bodies, plays sounds, loads scenes, saves the game and so on. The
actual work is done by libraries such as `quasar-physics` and `quasar-audio`,
which can also be used without entities. This crate connects them to the ECS.

```rust
use quasar_components::physics::{Body, Collider};
use quasar_components::{ComponentsPlugin, Transform};
use quasar_runtime::App;
use quasar_systems::physics::PhysicsPlugin;

let mut app = App::new();
app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d()));
let ball = (Body::default(), Collider::sphere(0.5), Transform::from_xyz(0.0, 5.0, 0.0));
app.world_mut().spawn(ball);
app.run_ticks(20);
```

```toml
quasar-systems = { git = "https://github.com/HungLo2020/Quasar", features = ["physics-3d"] }
```

No feature is on by default.

| Feature | Plugin |
|---|---|
| `physics-2d`, `physics-3d`, `vehicles` | [`PhysicsPlugin`](../../docs/physics.md) |
| `navigation` | [`NavigationPlugin`](../../docs/nav.md) |
| `behaviour-trees` | [`BehaviourTreePlugin`](../../docs/behaviour-trees.md) |
| `voxel` | [`VoxelPlugin`](../../docs/block-worlds.md) |
| `tilemap`, `liquid` | [`TileMapPlugin`](../../docs/tile-worlds.md) |
| `terrain`, `sky`, `water` | [`TerrainPlugin`, `SkyPlugin`, `WaterPlugin`](../../docs/outdoor-worlds.md) |
| `sprites` | [`SpritePlugin`](../../docs/rendering-2d.md) |
| `models` | [`ModelPlugin`](../../docs/animation.md) |
| `property-clips` | [`PropertyClipPlugin`](../../docs/animation.md#doors-lights-and-everything-else) |
| `particles` | [`ParticlePlugin`](../../docs/particles.md) |
| `sound`, `sound-device` | [`SoundPlugin`](../../docs/audio.md); `sound-device` plays on the speakers |
| `ui` | [`UiPlugin`](../../docs/game-ui.md) |
| `scenes` | [`ScenesPlugin`](../../docs/whole-games.md) |
| `saves` | [`SavesPlugin`](../../docs/saves.md) |
| `multiplayer` | [`MultiplayerPlugin`](../../docs/multiplayer.md) |
| `content` | [`ContentPlugin`](../../docs/content.md) |

The features ending in `-tools` add support for the editor and remote control.
Drawing is in [`quasar-render-standard`](../quasar-render-standard/README.md).

Guide: [Game components](../../docs/components.md)
