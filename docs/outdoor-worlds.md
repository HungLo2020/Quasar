# Outdoor worlds

Quasar has components for heightmap terrain, vegetation, skies with a day and
night cycle, clouds, rain and snow, and water with waves. Use them together or one at a time.
`StandardRenderPlugin` runs and draws them. With `PhysicsPlugin::three_d()`,
terrain and tree trunks are solid and objects float.

| Component | Feature of `quasar` | |
|---|---|---|
| `Terrain`, `Foliage`, `LoosePlant` | `terrain` (includes `sky`) | [Terrain](#terrain) and [vegetation](#vegetation) |
| `Sky`, `DayTime`, `Atmosphere` | `sky` | [Sky, time and air](#sky-time-and-air) |
| `Water`, `Floats` | `water` (includes `sky`) | [Seas, lakes and rivers](#water) |

Add these next to `render`. A server without graphics leaves `render` out: 3D
physics already runs terrain and water there, and `SkyPlugin` runs the time of
day and the weather.

[Terra Nova](https://github.com/HungLo2020/Quasar/tree/main/examples/terra-nova)
uses everything on this page. Run it with `cargo run --release -p terra-nova`.

## Terrain

```json
{ "id": "land", "components": {
    "Transform": {},
    "Terrain": { "heights": "island.png", "range": [-20, 180], "size": [4096, 4096], "grounds": "grounds.json" } } }
```

`heights` is a grayscale picture in the asset folder. `range` gives the heights
of black and white. Use a 16-bit PNG, because 8 bits show visible steps. The
terrain is centered on its entity, which can be moved but not rotated or scaled.

| Field | Default | |
|---|---|---|
| `heights`, `range` | none, `[0, 200]` | Heightmap, and the heights of its black and white |
| `generator`, `seed` | none, `0` | Function that makes the heights when there is no picture |
| `size` | `[1024, 1024]` | Extent along X and Z; `[0, 0]` is endless and needs a generator |
| `spacing` | `1` | Distance between height samples, which limits the smallest detail |
| `grounds`, `amounts` | grass and rock, all `1` | [Ground materials](#ground-materials), and how much of each shows |
| `distance` | `4000` | View distance |
| `detail` | `1` | Level of detail; `2` keeps full detail twice as far and draws about four times as much |
| `solid`, `shadows` | `true` | Collision, and casting shadows |
| `changes` | none | Edits made in the [editor](#in-the-editor) |
| `saves` | none | Folder for edits made during play, for games without [saved games](whole-games.md) |

### Generated terrain

`"generator": "hills"` is built in. Add your own by name with
`TerrainGenerators`:

```rust
use quasar::core::noise::{Fractal, Noise};

app.world_mut().resource_mut::<TerrainGenerators>().add("dunes", |terrain: &Terrain| {
    let noise = Noise::new(terrain.seed);
    move |x: f32, z: f32| noise.fbm2(x, z, Fractal::new(1.0 / 200.0, 4)) * 30.0
});
```

The outer closure runs once when a terrain loads, and the inner one returns the
height at a point. If you write it as a named function instead, let it return
`impl Fn(f32, f32) -> f32 + use<>`. `Terrain::endless("dunes", 7)` makes an endless terrain from
it. To also set ground materials (roads, river beds) or cut holes (cave mouths),
return a type that implements `TerrainShape` instead of a closure.

### Ground materials

The `grounds` file lists up to eight materials and the heights and slopes they
cover. Later entries cover earlier ones:

```json
{ "format": 1, "grounds": [
    { "name": "grass", "picture": "grass.png", "size": 3, "bumps": 0.6 },
    { "name": "rock", "picture": "rock.png", "size": 9, "slope": [36, 90], "blend": 8 },
    { "name": "snow", "color": [0.95, 0.97, 1], "height": [260, 9000], "slope": [0, 42], "ragged": 25 } ] }
```

| Field | Default | |
|---|---|---|
| `picture`, `size` | none, `4` | Tiling texture, and the width of one tile in units |
| `color` | white | Multiplied with the texture |
| `shine`, `bumps` | `0`, `0.5` | Reflectivity, and surface relief derived from the texture's brightness |
| `height`, `slope` | everywhere | Range of heights, and of slopes in degrees (0 is flat) |
| `blend` | `4` | Width of the transition, in units of height and degrees of slope |
| `ragged` | `0` | Irregularity of the height limits, in units |

### Reading and changing terrain

The engine adds `TerrainLand` to the entity. It gives the height, normal and
material at any point, including far from the camera, and applies edits:

<!-- sample: #[derive(Resource)] struct Shovel { at: Vec3 } -->
```rust
use quasar::terrain::{Brush, Stroke};

fn dig(mut lands: Query<(&mut TerrainLand, &GlobalTransform)>, shovel: Res<Shovel>) {
    for (mut land, transform) in &mut lands {
        let at = TerrainLand::inside(transform, shovel.at);
        if land.ground(at.x, at.z) != Some("rock") {
            let brush = Brush { at: [at.x, at.z], radius: 2.0, ..Brush::default() };
            land.apply(&brush, &Stroke::Raise(-0.5));
        }
    }
}
```

`TerrainLand::inside` converts a world position to the terrain's space. The
other strokes are `Flatten`, `Smooth`, `Roughen`, `Paint`, `Unpaint`, `Cut` (a
hole) and `Fill`. Rendering and collision update by themselves. Physics raycasts
hit terrain and trunks like any other collider.

A terrain has one height per point. For caves, arches and tunnels, place models
over a hole or use [voxels](voxel.md). An `Agent` finds its
way across a terrain by itself; see [Pathfinding](nav.md#landscapes).

## Vegetation

Add `Foliage` to the entity with the `Terrain`:

```json
"Foliage": { "plants": "plants.json", "seed": 4 }
```

Without a `plants` file you get grass, flowers, bushes, trees and stones. A file
defines each kind and where it grows:

```json
{ "format": 1, "plants": [
    { "name": "grass", "shape": "grass", "density": 300, "grounds": ["grass"], "lean": 1, "distance": 60 },
    { "name": "oak", "shape": { "model": "models/oak.glb" }, "density": 0.7, "grounds": ["grass"],
      "slope": [0, 28], "clumps": 0.75, "clump_size": 70, "shadows": true, "distance": 900, "trunk": [0.4, 6] } ] }
```

| Field | Default | |
|---|---|---|
| `shape` | `"grass"` | `grass`, `flower`, `bush`, `tree`, `pine`, `stone`, or a glTF `model` |
| `color`, `size` | white, `[0.7, 1.3]` | Tint, and the range of random scales |
| `density` | `10` | Plants per 10 × 10 units |
| `grounds`, `height`, `slope` | all, all, `[0, 35]` | Where it grows |
| `clumps`, `clump_size` | `0`, `25` | Grouping from 0 (even) to 1 (wide gaps), and the width of a group |
| `lean`, `wind` | `0`, `1` | How far it tilts with the slope, and how much it sways |
| `distance`, `shadows` | `80`, `false` | View distance, and casting shadows |
| `trunk` | `[0, 0]` | Radius and height of the collider; zero is not solid |

`"solid": false` on `Foliage` turns all trunk colliders off. The
`FoliageQuality` resource scales the view `distance` and `density` for a
graphics menu.

`TerrainPlants`, on the same entity, finds, removes and adds single plants. A
`LoosePlant` draws one plant as an entity of its own, for example a felled tree:

<!-- sample: #[derive(Resource)] struct Axe { from: Vec3, direction: Vec3 } -->
```rust
use quasar::components::{Foliage, LoosePlant};
use quasar::systems::foliage::TerrainPlants;

fn chop(axe: Res<Axe>, mut lands: Query<(&TerrainLand, &Foliage, &mut TerrainPlants)>, mut commands: Commands) {
    for (land, foliage, mut plants) in &mut lands {
        let Some((tree, _distance)) = plants.cast_ray(land, axe.from, axe.direction, 3.0) else { continue };
        let kind = plants.kind(tree.id).map(|k| k.name.clone()).unwrap_or_default();
        plants.remove(tree.id);
        commands.spawn((
            LoosePlant { plants: foliage.plants.clone(), kind },
            Transform::from_translation(tree.at).with_rotation(tree.turn).with_scale(Vec3::splat(tree.size)),
            Body::default(),
            Collider::capsule(0.3, 5.0),
        ));
    }
}
```

The ray is in the terrain's space, as for `TerrainLand`. If the terrain is not
at the origin, convert the ray and the new entity's position.

## Sky, time and air

```json
{ "id": "sky", "components": {
    "Sky": {},
    "DayTime": { "hour": 8, "day_length": 1200 },
    "Atmosphere": { "clouds": 0.3 } } }
```

### Sky

`Sky` draws the background, lights the scene and casts its shadows, so an
outdoor scene needs no `Light`. While there is one, the camera's `clear_color`
and `ambient` are ignored.

| Field | |
|---|---|
| `day`, `sunset`, `night` | Colors at the `top` and the `horizon`, and the `ambient` light. Leave out what should stay as it is |
| `air` | [Colors as real air gives them](#colors-of-real-air), in place of `day` and `sunset` |
| `bodies` | Up to 6 [suns and moons](#suns-and-moons); the first one also sets day and night. Default: a sun and a moon |
| `stars`, `clouds`, `cloud_color` | Amounts from 0 to 1, and the color of clouds |
| `picture` | Panorama, twice as wide as high, that replaces the drawn sky |
| `haze` | Distance at which the horizon color hides everything (default `5000`, `0` is off) |
| `turn` | Rotation in degrees; at 0 the sun rises at +X |
| `shadows`, `shadow_distance` | Shadows, and how far from the camera they reach (default `150`; shorter is sharper) |

#### Colors of real air

With `air`, a sky gets its colors from how the air of a planet scatters sunlight. Noon is
blue, a low sun turns red and lights everything in that color, and far away hills are
brighter toward the sun. `{}` is the air of the earth. In the editor, add "Realistic sky".

```json
"Sky": { "air": {} }
```

![The same bay at noon, before sunset, and with the sky of an altitude of 12 km](assets/real-sky.jpg)

| Field | Default | |
|---|---|---|
| `dust` | `0.004` | Dust and mist: `0.001` is clear mountain air, `0.05` a hot hazy day |
| `altitude` | `0` | How far above sea level the scene is, in km. The sky gets darker, and black near `100` |
| `brightness` | `2` | How bright the sky is next to the sun. `1` is as measured, `2` as in photos |
| `adapt` | `0.35` | How far eyes get used to dusk: `0` is as dark as it is, `1` as bright as noon |
| `scatter` | `[0.0058, 0.0136, 0.0331]` | Red, green and blue that the air scatters. The strongest colors the day, the others the sunset |
| `ozone` | `[0.00065, 0.0019, 0.00009]` | Colors that are swallowed high up |
| `height`, `dust_height` | `8`, `1.2` | How far up, in km, a third of the air and of the dust is left |
| `dust_forward`, `dust_dark` | `0.8`, `0.00044` | How narrow the ring around the sun is, and how much light dust swallows |
| `radius`, `thickness` | `6360`, `100` | The planet and its air, in km |
| `ground` | `[0.3, 0.3, 0.3]` | The color of the planet, which shines back into its air |

On another planet, the day can be yellow and the sunset blue:

```json
"Sky": { "air": { "scatter": [0.02, 0.013, 0.006], "ozone": [0, 0, 0], "dust": 0.01 } }
```

`night`, `bodies`, clouds, `haze` and `Atmosphere` work as in other skies. The sun's
`light` is how bright it is before it gets into the air. If you change these fields while a
game runs, the next frame takes about 30 ms longer; time that passes and `altitude` cost
2 to 3 ms now and then.

#### Suns and moons

Each entry of `bodies` has a `color`, a `size` in degrees, and a `light` that it casts
on the scene. `behind` is how many hours it rises after the sun, `tilt` how far its
path leans from the zenith in degrees, `glow` the halo around it, and `phase` how much
of it is lit. This sky has a sun and a large red moon that rises six hours later:

```json
"Sky": { "bodies": [ {}, { "color": [1, 0.4, 0.3], "size": 8, "light": 0.2, "glow": 0.1, "behind": 6 } ] }
```

### Time of day

`DayTime` has the `hour` (0 to 24, default 10) and the `day` count.
`day_length` is the length of a day in seconds, and the default of `0` stops the
clock. `is_between(20.0, 5.0)` works across midnight. To sleep until morning,
skip the hours until then:

```rust
fn sleep(mut times: Query<&mut DayTime>) {
    for mut time in &mut times {
        let hours = time.until(8.0);
        time.skip(hours);
    }
}
```

### Clouds, wind and rain

`Atmosphere` is what is in the air. It goes on the entity with the `Sky` or on one of
its own:

```json
"Atmosphere": { "clouds": 1, "gloom": 0.6, "sun": 0.12, "sight": 900,
                "haze": [0.36, 0.42, 0.48, 0.8], "rain": 0.55, "wind": [4.7, -1.7] }
```

| Field | Default | |
|---|---|---|
| `clouds`, `gloom` | `0`, `0` | Clouds on top of the sky's own, and how dark they are |
| `sun` | `1` | How much of the sun's light comes through |
| `sight`, `haze` | `0`, none | Distance at which haze hides everything, and its color with its strength as the fourth number |
| `rain`, `snow`, `dust` | `0` | How much falls or blows about. Each has a color, such as `rain_color` |
| `roofs` | `true` | Rain and snow stay out from under roofs |
| `wind` | `[1.9, -0.7]` | Velocity along X and Z. Plants, waves and particles follow it |
| `flash` | `0` | Lights up the sky, for lightning |

Nothing in it changes by itself. For weather, change the fields from a system in
`PreTick` before `SkySystems`:

```rust
use quasar::systems::sky::SkySystems;

fn cloud_over(clock: Res<Clock>, mut airs: Query<&mut Atmosphere>) {
    let step = clock.step_duration().as_secs_f32();
    for mut air in &mut airs {
        air.clouds = (air.clouds + step / 20.0).min(1.0);
        air.rain = (air.clouds - 0.8).max(0.0) * 3.0;
    }
}

app.add_systems(PreTick, cloud_over.before(SkySystems));
```

[Terra Nova's `weather.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/terra-nova/src/weather.rs)
is a whole weather system to copy: kinds of weather in a JSON file, which take turns
and blend into each other, with lightning.

The `Wind` resource has the wind of every level. Without an `Atmosphere` you can set it
yourself.

## Water

```json
{ "id": "sea", "components": { "Transform": {}, "Water": { "waves": 0.4 } } },
{ "id": "lake", "components": { "Transform": { "translation": [300, 42, 80] }, "Water": { "size": [120, 90], "waves": 0.03 } } },
{ "id": "river", "components": { "Transform": {},
    "Water": { "points": [[0, 40, 0, 6], [60, 32, 20, 8], [140, 1, 30, 14]], "flow": 3 } } }
```

Water without a `size` is an endless sea at the height of its entity. Each of a
river's `points` is x, y, z and the river's width there, starting upstream. In
code, use `Water::sea()`, `Water::lake(size)` and `Water::river(points, flow)`.

| Field | Default | |
|---|---|---|
| `waves`, `wind` | `0.12`, `0.03` | Wave height, and what each unit per second of wind adds |
| `wave_length`, `wave_speed`, `direction` | `14`, `1`, `25` | Shape and heading of the waves, in degrees |
| `flow` | `0` | Current in units per second, along the river or in `direction` |
| `depth` | `0` | How far down the water reaches; `0` has no bottom |
| `clear` | `9` | Visibility under water |
| `color`, `deep` | blue-green | Tint of what is under water, and the color of the water itself |
| `foam` | `0.5` | Foam on shores and crests |
| `kind`, `density`, `drag` | `"water"`, `1`, `2` | Name of the liquid, and how it carries and slows objects |

`Floats` makes a body float, tilt with the waves and drift with the current:

```json
{ "id": "raft", "components": { "Transform": { "translation": [0, 2, 0], "scale": [2.4, 0.5, 3.2] },
    "Mesh": {}, "Body": {}, "Collider": {}, "Floats": { "density": 0.35 } } }
```

It is as large as its `Collider`, `Mesh` or `Sprite`. Give `Floats` a `size` if it has
only a model file. Its `density` is relative to water at 1: wood is about 0.6 and stone 2.5. A
`Character` with `Floats` can swim, with `Character::swim` as its vertical
speed. `InLiquid` tells how deep an entity is, and the message `LiquidTouched`
is sent when it enters or leaves the water.

The system parameter `Waters` answers for any place. `waters.surface(x, z)`
returns the height including waves, with the water's entity, and `waters.depth(point)`
how far under water a point is. Set the `WaterQuality` resource to `Low` to reflect only the sky.

## Changing the world during play

Every field on this page can change while the game runs. Lower the sea through
its `Transform`, blend the sky's colors, or raise `amounts` on `Terrain` and
`Foliage` from 0 to 1: ground materials spread in patches and plants appear one
by one.

Terra Nova turns a barren planet green this way. Its
[src/values.rs](https://github.com/HungLo2020/Quasar/blob/main/examples/terra-nova/src/values.rs)
drives many fields from one number with a JSON file, and is easy to copy.

## Levels, saves and multiplayer

- **Levels:** each level has its own terrain, sky, wind and water. The camera
  sees those of the level it is in. `waters.level(level)` and `wind.level(level)`
  read another one.
- **Saved games:** changes to terrain and plants are saved automatically. Add
  `Persistent` to the entity with `DayTime` and `Atmosphere` to save them as well.
- **Large worlds:** terrain and waves stay in place when a `MovingOrigin` shifts
  the world.
- **Multiplayer:** add `Shared` to the terrain entity and to the one with
  `DayTime` and `Atmosphere`. Run your weather only on the host, with
  `run_if(decides)`. Only the host changes the land, too; clients send it a
  request. See [Multiplayer](multiplayer.md).

[Scenes and levels](whole-games.md) covers levels and moving origins, and [Saved
games](saves.md) covers saving.

## In the editor

Add > Landscape makes an entity with a `Terrain` and `Foliage`. Select it to use
the **Landscape** panel:

- **Sculpt** raises, lowers, flattens, smooths, roughens, paints, and cuts or
  fills holes. Hold Shift for the opposite and Ctrl to smooth.
- **Plant** sows a kind of plant, clears plants, or places one. Hold Shift to
  clear.

Each stroke is one undo step. Edits are stored as JSON in `lands/`, in the files
named by `Terrain::changes` and `Foliage::changes`.

Scripts and AI agents use the same tools as [editor actions](editor.md):

```json
{"action": "terrain.sculpt", "args": {"centers": [[0, 0], [80, 20]], "mode": "flatten", "height": 12, "radius": 8}}
{"action": "terrain.sculpt", "args": {"centers": [[40, 10]], "mode": "paint", "ground": "rock", "radius": 5}}
{"action": "terrain.plant", "args": {"centers": [[120, 40]], "mode": "sow", "kind": "tree", "radius": 30}}
{"action": "terrain.inspect", "args": {"at": [40, 10]}}
```

## Performance

If drawing is slow, reduce these in order: `FoliageQuality`, `Terrain::detail`,
`Sky::shadow_distance`, then `WaterQuality`.

## Without components

The components are built on two libraries that don't use the ECS.

### Terrain and plants without components

[`quasar-terrain`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-terrain)
has the land, its materials and its plants:

<!-- sample: use quasar::math::Vec3; -->
```rust
use quasar_terrain::{Brush, Grounds, Land, LandSettings, PlantKinds, Plants, Stroke};
use std::sync::Arc;

let shape = Arc::new(|x: f32, _z: f32| (x * 0.05).sin() * 4.0);
let mut land = Land::new(shape, Grounds::default(), LandSettings::default());

land.apply(&Brush { at: [10.0, 0.0], radius: 6.0, ..Brush::default() }, &Stroke::Raise(3.0));
let height = land.height(10.0, 0.0); // None over a hole

let plants = Plants::new(Arc::new(PlantKinds::default()), 4);
let nearby = plants.near(&land, Vec3::ZERO, 20.0, None);
```

`HeightPicture` with `PictureShape` uses a heightmap. `Detail` selects the
`Tile`s to draw from a camera position, and lists the ones to build, which other
threads can do. `Changes` stores edits as JSON.

### Sky and water without components

[`quasar-outdoors`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-outdoors)
computes skies and waves for a moment in time:

<!-- sample: let (seconds, boat) = (0.0, Vec3::ZERO); -->
```rust
use quasar_outdoors::{Atmosphere, Sky, SkyNow, Water, WaterSurface};

let rain = Atmosphere { clouds: 1.0, gloom: 0.6, rain: 0.5, ..Atmosphere::default() };
let evening = SkyNow::at(&Sky::default(), 18.5, Some(&rain));

let sea = Water::sea();
let surface = WaterSurface::new(&sea, Vec3::ZERO, rain.wind, seconds);
let depth = surface.depth(boat);
```

With `Sky::air`, `SkyNow::scattered` tells the color in any direction, and `sunward` what
haze looks like toward the sun. `air_view` calculates these colors for a renderer of your own:

<!-- sample: use quasar_outdoors::{Sky, SkyNow}; -->
```rust
use quasar_outdoors::{Air, air_view};

let sky = Sky { air: Some(Air::default()), ..Sky::default() };
let dusk = SkyNow::at(&sky, 17.7, None);
let west = dusk.scattered.map(|air| air.color(Vec3::new(-1.0, 0.1, 0.0).normalize()));

// The sun 5 degrees high, for a sun whose light is 1.
let view = air_view(&Air::default(), 5f32.to_radians().sin());
let light_left = view.sun;
```

`WaterSurface::soak` tells how much of a box is under water. To draw the results with `quasar-render-3d`,
use `SkyScene::new`, `Falling::of` for rain, snow and dust, and `WaterScene`
with `WaterRenderer`. Call `WaterRenderer::begin_frame` once per frame, before the
first water.
