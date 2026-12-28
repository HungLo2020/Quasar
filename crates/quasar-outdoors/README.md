# quasar-outdoors

Skies, clouds, haze, rain and water with waves for [Quasar](../../README.md), computed for
any moment in time. It does not depend on the ECS or a renderer.

```rust
use quasar_math::Vec3;
use quasar_outdoors::{Atmosphere, Sky, SkyNow, Water, WaterSurface};

let rain = Atmosphere { clouds: 1.0, gloom: 0.6, rain: 0.5, ..Atmosphere::default() };
let evening = SkyNow::at(&Sky::default(), 18.5, Some(&rain));
println!("sky {:?}, light {:?}", evening.top, evening.light);

let surface = WaterSurface::new(&Water::sea(), Vec3::ZERO, rain.wind, 12.0);
println!("{} units under water", surface.depth(Vec3::new(3.0, -1.0, 5.0)));
```

- `Sky` and `SkyNow`: colors, sun and moons, stars, clouds and lighting at an
  hour of the day.
- `Air`: colors of a sky from how a planet's air scatters sunlight, for `Sky::air` or, with
  `air_view`, on their own.
- `Atmosphere`: extra clouds, haze, wind, rain, snow, dust and lightning at one
  moment.
- `Water` and `WaterSurface`: seas, lakes and rivers with waves, and the depth,
  current and buoyancy of a box in them (`soak`).

```toml
quasar-outdoors = { git = "https://github.com/HungLo2020/Quasar" }
```

`quasar-render-3d` draws the results. In the `quasar` crate, use the `sky` and
`water` features, which also add the `Sky`, `DayTime`, `Atmosphere` and `Water`
components.

Guide: [Outdoor worlds](../../docs/outdoor-worlds.md)
