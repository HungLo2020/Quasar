# quasar-components

Shared engine components: the data every game's entities have in common,
so tools, scenes, streaming and replication can work with any game.

* `transform`: `Transform` and `GlobalTransform` with deterministic
  hierarchy propagation over `ChildOf`/`Children`.
* `save`: which entities are saved with the game (`Persistent`).
* `render`: what entities look like (`Camera`, `Mesh`, `Sprite`,
  `Light`, `Text`, `Animation`, chosen by an `Animator`), drawn by the standard render plugin in
  `quasar-render-standard`, as are `sprites` (`SpriteSheet`), `tilemap` (`TileMap`,
  `TileWorld`), `light2d` (`Lighting2d`, `Light2d`), `particles`
  (`Particles`) and `look` (`Look`: fog, bloom and colors; `ShaderPack`).
* `voxel`: `VoxelWorld`, a world of blocks, with `VoxelViewer` and
  `VoxelOutline`; run by `quasar-systems` and drawn by the standard renderer.
* `liquid`: `Floats` and `InLiquid`, for what swims in water and in the
  liquids of tile maps.
* `terrain`: `Terrain`, a landscape, with `Foliage` and `LoosePlant`; `sky`: `Sky`,
  `DayTime`, `Weather` and `Wind`; `water`: `Water`.
* `level`: `Level`, a place of its own such as another dimension; `InLevel`,
  `ViewedLevel` and what lets levels rest.
* `position`: `MovingOrigin` and `WorldPosition`, for accurate places very far
  away.
* `multiplayer`: `Shared`, `EachPlayer`, `Owner`, `SeenByOthers`, for games with
  friends, run by `quasar-systems`.
* `behaviour`: `add_behaviour`, small things that objects do, in an exact
  order; `Turn`, `Dice` and `Behaviours`.
* `kind`: `Kind`, the name of a file with components, filled in by
  `quasar-systems`.
* `physics`: `Body`, `Collider`, `Character`, `Joint`..., moved by
  `quasar-systems`.
* `vehicle`: `Vehicle`, `Wheel`, `Seat` and `Sitting`, `ChaseCamera`, moved by
  `quasar-systems` with 3D physics.
* `navigation`: `Agent`, which finds its own way, steered by
  `quasar-systems`.
* `sound`: `Sound`, played by `quasar-systems`.
* `ui`: `UiPanel`, `UiButton`..., the on-screen UI, worked by `quasar-systems`
  and drawn by the standard renderer.
* `motion`: draws what ticks move smoothly in between.

`ComponentsPlugin` registers the types and adds transform propagation, smooth
movement, levels, behaviours and the moving origin.

## Using it

```toml
[dependencies]
quasar-components = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `components` feature (`quasar::components`).

Guides: [Game components](../../docs/components.md), [Menus, scenes, levels and saves](../../docs/whole-games.md), [Behaviours](../../docs/behaviours.md). All crates: [docs/crates.md](../../docs/crates.md).
