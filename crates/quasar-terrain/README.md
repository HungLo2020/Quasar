# quasar-terrain

Large smooth landscapes, kilometres wide: from a height picture or a function,
made of up to eight kinds of ground, dug and painted while the game runs. It draws
nothing and knows no entities.

* `Land` answers how high the ground is anywhere, which way it faces and what it
  is made of. Its shape is a `HeightPicture` or any function of x and z
  (`TerrainShape`), and nothing of it has to be loaded.
* `Grounds` is a readable JSON file: grass, rock, snow, each with the heights and
  slopes it lies on.
* `apply` changes the land with a `Brush` and a `Stroke`: raise, flatten, smooth,
  roughen, paint, cut holes. `Changes` keeps that apart from the shape, in small
  readable files.
* `Plants` are grown by the rules of `PlantKinds`, the same ones every time, and can be
  felled and planted one by one or with a brush.
* `Detail` picks the squares to draw from where the camera is, fine nearby and
  coarser further away, and tells which `Tile`s to make on other threads.

## Using it

```toml
[dependencies]
quasar-terrain = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
the `terrain` feature (`quasar::terrain`), and the component `Terrain` does all
of this for a game.

Guide: [Outdoor worlds](../../docs/outdoor-worlds.md).
All crates: [docs/crates.md](../../docs/crates.md).
