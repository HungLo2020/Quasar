# quasar-systems

What makes the components of `quasar-components` work in a game on
`quasar-runtime`. `quasar-physics`, `quasar-nav`, `quasar-tilemap`, `quasar-voxel-world`,
`quasar-audio` and `quasar-ui` do the work and stay usable on their own, without entities; this crate joins them
to a game's entities.

| Feature | Adds |
|---|---|
| `physics-2d`, `physics-3d` | `physics::PhysicsPlugin`: `Body`, `Collider`, `Character`, `Joint`; in 3D also `Vehicle`, `Seat`, `ChaseCamera` |
| `navigation` (with a physics feature) | `navigation::NavigationPlugin`: `Agent`, in 3D, seen from above, or jumping and climbing in 2D with gravity |
| `building` (with a physics feature) | `building::BuildPlugin`: previews, snaps, places and removes the pieces of a `PieceKinds` |
| `tilemap` | `tilemap::TileMapPlugin`: `TileMap`, whose tiles are in a `TileGrid`; `TileWorld`, for worlds too big for memory, made by a `TileGenerator`; liquids, and what `Floats` in them. Physics makes its solid tiles solid; the standard renderer draws it. |
| `machines` | `machines::MachinesPlugin`: `Factory`, whose machines, belts, power and pipes work on while their entities sleep, and `Machine`, what one of them looks like. |
| `voxel` | `voxel::VoxelPlugin`: `VoxelWorld`, whose blocks are in a `Voxels`. Physics makes them solid, or moves them as ships of blocks that come apart (`VoxelSplit`); `VoxelGrids` finds the block under a ray; `carry_to_level` takes a ship to another level with all `aboard`; the standard renderer draws them. |
| `voxel-tools` | the remote query `voxel.inspect`, and what the editor needs to edit block worlds |
| `sprites` | `sprites::SpritePlugin`: plays the clips of sprite sheets and sends their `AnimationEvent`s. The standard renderer adds it and draws them. |
| `particles` | `particles::ParticlePlugin`: `Particles`. The standard renderer adds and draws it. |
| `terrain` | `terrain::TerrainPlugin`: `Terrain`, whose ground is in a `TerrainLand`, and `Foliage`, whose plants are in a `TerrainPlants`. Physics makes both solid. |
| `sky` | `sky::SkyPlugin`: `Sky`, `DayTime` and `Weather`, and the `Wind` |
| `water` | `water::WaterPlugin`: `Water`, and what `Floats` in it; `Waters` answers how deep it is |
| `values` | `values::ValuesPlugin`: `WorldValues`, and the fields of other components that follow them |
| `sound`, `sound-device` | `sound::SoundPlugin`: `Sound`, heard on the computer's speakers with `sound-device` |
| `scenes` | `scenes::ScenesPlugin`: `Scenes`, which goes from one scene file to the next, loading in the background, and `LoadingState` |
| `saves` | `saves::SavesPlugin`: `Saves`, save slots with everything that is `Persistent`, and `Sleepers`, what sleeps while its part of the world is unloaded, ships with their blocks too |
| `multiplayer` | `multiplayer::MultiplayerPlugin`: `Multiplayer`, which hosts and joins; what is `Shared` is seen by all, and there is one of `EachPlayer` for everyone. `multiplayer::friends`: join by name through a store |
| `content` | `content::ContentPlugin`: `Content`, objects (`Kind`), blocks and other lists from the files of packs, read again when they change |
| `check` | `check::SideBySide` and `check::CheckPlugin`: compare a game with another version of it, or with a recording, after every tick |
| `scene-tools`, `content-tools`, `save-tools`, `multiplayer-tools` | the same for the editor and remote control |
| `ui` | `ui::UiPlugin`: `UiPanel`, `UiButton` and the rest, and `UiSlots`, which move the items of an `Inventory`. The standard renderer of `quasar-render-graph` adds and draws it. |

None is on by default.

## Using it

```toml
[dependencies]
quasar-systems = { git = "https://github.com/HungLo2020/Quasar", features = ["physics-3d"] }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate the
features are `physics-2d`, `physics-3d`, `navigation`, `tilemap`, `voxel-world`, `terrain`, `sky`, `water`, `values`, `machines`, `sound`, `scene`, `saves`, `multiplayer`, `content`, `check` and `game-ui`
(`quasar::systems`), and the names are in `quasar::prelude`.

Guides: [Game components](../../docs/components.md), [Menus, scenes, levels and saves](../../docs/whole-games.md), [Playing together](../../docs/multiplayer.md), [Content in files](../../docs/content.md), [Swap a part, keep the game exact](../../docs/exact-games.md), [Big 2D worlds](../../docs/tile-worlds.md), [Outdoor worlds](../../docs/outdoor-worlds.md), [Vehicles](../../docs/vehicles.md), [Machines](../../docs/machines.md). All crates: [docs/crates.md](../../docs/crates.md).
