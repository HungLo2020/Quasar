# quasar-liquid

Water, lava and honey in worlds made of cells: they fall, spread, level out and
rest when they are still. It works on anything that can say how much liquid a
cell has and whether liquid can be in it: tiles seen from the side, voxels, or a
grid of your own. It draws nothing and knows no entities.

* `Liquids` moves what is in a `LiquidSpace`. `wake` a place when something
  beside it changed, `pour` liquid in, and `tick` with a limit on the work.
* Amounts are whole numbers (`FULL` is 1000) and only move, so nothing is made
  or lost, and every run goes the same.
* `LiquidRules` is a readable JSON file with the kinds of liquid: speed, how thin
  it spreads, how heavy it is, colors and light.
* `take_meetings` tells where two kinds touch, for stone from lava and water, and
  `take_reached` where liquid came to a place that was dry.
* A place at rest costs nothing: only cells that something happened to are
  looked at.

Limits: there is no pressure, so water doesn't rise on the far side of a
U-shaped pipe. A flood that needs more work than a tick allows gets slower.

`quasar-tilemap` uses it for the liquids of maps, and `quasar-voxel` has
`LiquidVoxels` for blocks (feature `liquid`).

## Using it

```toml
[dependencies]
quasar-liquid = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
the `liquid` feature (`quasar::liquid`).

Guide: [Water, lava and honey](../../docs/tile-worlds.md#water-lava-and-honey).
All crates: [docs/crates.md](../../docs/crates.md).
