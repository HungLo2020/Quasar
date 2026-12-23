# quasar-outdoors

Skies, weather and water with waves for [Quasar](../../README.md), computed for
any moment in time. It does not depend on the ECS or a renderer.

```rust
use quasar_math::Vec3;
use quasar_outdoors::{Sky, SkyNow, Water, WaterSurface, WeatherKind};

let rain = WeatherKind::built_in("rain").unwrap();
let evening = SkyNow::at(&Sky::default(), 18.5, Some(&rain), 0.0);
println!("sky {:?}, light {:?}", evening.top, evening.light);

let surface = WaterSurface::new(&Water::sea(), Vec3::ZERO, [rain.wind, 0.0], 12.0);
println!("{} units under water", surface.depth(Vec3::new(3.0, -1.0, 5.0)));
```

- `Sky` and `SkyNow`: colors, sun and moons, stars, clouds and lighting at an
  hour of the day.
- `Weather` and `WeatherRun`: blending between kinds of weather, random changes,
  lightning and sounds. `read_weather` loads custom kinds from JSON.
- `Water` and `WaterSurface`: seas, lakes and rivers with waves, and the depth,
  current and buoyancy of a box in them (`soak`).

```toml
quasar-outdoors = { git = "https://github.com/HungLo2020/Quasar" }
```

`quasar-render-3d` draws the results. In the `quasar` crate, use the `sky` and
`water` features, which also add the `Sky`, `DayTime`, `Weather` and `Water`
components.

Guide: [Outdoor worlds](../../docs/outdoor-worlds.md)
