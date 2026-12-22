# quasar-outdoors

Skies, weather and water with waves: what they look like at any moment, and how
deep something is in the water. It draws nothing and knows no entities.

* `Sky` has the colors of a day hour by hour, the sun, moons and planets, and the
  stars. `SkyNow::at` gives everything a renderer needs at one hour in some
  weather.
* `Weather` says what the weather is and what it may change into. `WeatherRun`
  blends one kind into the next, takes random turns, lets lightning strike, and
  tells which sounds are heard. `read_weather` reads a game's own kinds.
* `Water` is a sea, a lake or a river. `WaterSurface` is where it is at one
  moment: `depth` and `wave` at a point, and `soak` for how deep a box is in and
  where the water carries it.

`quasar-render-3d` draws all of it (`SkyScene::new`, `Falling::of`,
`WaterScene`). The components `Sky`, `Weather` and `Water` hold the types of this
crate, so a game with entities uses the same ones.

## Using it

```toml
[dependencies]
quasar-outdoors = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
`quasar::outdoors`, with the feature `sky`, `water` or `render-3d`.

Guide: [Outdoor worlds](../../docs/outdoor-worlds.md).
All crates: [docs/crates.md](../../docs/crates.md).
