# Outdoor worlds

Hills to the horizon, a sky with days and weather, a sea, forests, and a planet
that changes bit by bit. Each is a component that works on its own, in a scene
file or from code. `StandardRenderPlugin` runs and draws them all; with
`PhysicsPlugin::three_d()` the ground and the trunks are solid and things float.

The sample [Terra Nova](https://github.com/HungLo2020/Quasar/tree/main/examples/terra-nova)
has everything on this page:

```sh
cargo run --release -p terra-nova
```

| What | Component | Feature of `quasar` |
|---|---|---|
| [Land](#land) and [plants](#plants) | `Terrain`, `Foliage`, `LoosePlant` | `terrain` |
| [The sky, days and weather](#the-sky) | `Sky`, `DayTime`, `Weather` | `sky` |
| [Seas, lakes and rivers](#water) | `Water`, `Floats` | `water` |
| [Worlds that change](#worlds-that-change) | `WorldValues` | `values` |

`render` turns all four on. A server without graphics takes the ones it needs
and adds `SkyPlugin`, `WaterPlugin` and `ValuesPlugin` itself.

## Land

```json
{ "id": "land", "components": {
    "Transform": {},
    "Terrain": { "heights": "island.png", "range": [-20, 180], "size": [4096, 4096], "grounds": "grounds.json" } } }
```

The heights come from a grey picture (16-bit PNGs are smooth) or from code:

```rust
app.world_mut().resource_mut::<TerrainGenerators>().add("dunes", |terrain: &Terrain| {
    let noise = Noise::new(terrain.seed);
    move |x: f32, z: f32| noise.fbm2(x, z, Fractal::new(1.0 / 200.0, 4)) * 30.0
});
```

Name it in `generator`. With `"size": [0, 0]` such a land has no end. `hills` is
built in. A type of your own that implements `TerrainShape` can also lay roads and cut
the mouths of caves.

| Field | |
|---|---|
| `spacing` | how far apart its points are: the smallest thing one can dig |
| `distance`, `detail` | how far one sees it, and how far away it is still fine |
| `solid`, `shadows` | whether things collide with it, and whether it casts shadows |
| `amounts` | how much of each kind of ground shows, for [worlds that change](#worlds-that-change) |
| `changes` | what was sculpted in the editor |
| `saves` | a folder for what changes in play, for games without [saved games](#levels-saved-games-and-far-places) |

`grounds` is a file with up to eight kinds of ground and where they lie. Later ones cover
earlier ones:

```json
{ "format": 1, "grounds": [
    { "name": "grass", "picture": "grass.png", "size": 3, "bumps": 0.6 },
    { "name": "rock", "picture": "rock.png", "size": 9, "slope": [36, 90], "blend": 8 },
    { "name": "snow", "color": [0.95, 0.97, 1], "height": [260, 9000], "slope": [0, 42], "ragged": 25 } ] }
```

### Asking and digging

`TerrainLand` is on the same entity. It answers for any place, near or far, and
nothing has to be loaded:

```rust
fn dig(mut lands: Query<(&mut TerrainLand, &GlobalTransform)>, shovel: Res<Shovel>) {
    for (mut land, place) in &mut lands {
        let at = TerrainLand::inside(place, shovel.at);
        let on = land.ground(at.x, at.z);          // Some("grass")
        let brush = Brush { at: [at.x, at.z], radius: 2.0, ..Brush::default() };
        if on != Some("rock") {
            land.apply(&brush, &Stroke::Raise(-0.5));
        }
    }
}
```

`Stroke` can also flatten, smooth, roughen, paint, and cut holes for caves. What is
drawn and solid follows. A ray of `Physics` hits land and trunks as it hits
everything else.

A landscape has one height at each place. For arches and tunnels put models over
a hole, or use [voxels](voxel.md). An `Agent` finds its way around bodies and
over floors, but not across a landscape yet.

## Plants

Put `Foliage` on the entity with the `Terrain`:

```json
"Foliage": { "plants": "plants.json", "seed": 4 }
```

Without a file there is grass, flowers, bushes, trees and stones. In a file each kind
says what it looks like and where it grows:

```json
{ "format": 1, "plants": [
    { "name": "grass", "shape": "grass", "density": 300, "grounds": ["grass"], "lean": 1, "distance": 60 },
    { "name": "oak", "shape": { "model": "models/oak.glb" }, "density": 0.7, "grounds": ["grass"],
      "slope": [0, 28], "clumps": 0.75, "clump_size": 70, "shadows": true, "distance": 900, "trunk": [0.4, 6] } ] }
```

`density` is how many stand on 10 by 10 units. `trunk` is the radius and height of what
one bumps into. Plants bend in the wind, and disappear one by one in the
distance. The resource `FoliageQuality` has the `distance` and `density` for a settings menu.

`TerrainPlants` finds, fells and plants them:

```rust
fn chop(axe: Res<Axe>, mut lands: Query<(&TerrainLand, &Foliage, &mut TerrainPlants)>, mut commands: Commands) {
    for (land, foliage, mut plants) in &mut lands {
        let Some((tree, _)) = plants.cast_ray(land, axe.from, axe.way, 3.0) else { continue };
        let kind = plants.kind(tree.id).map(|k| k.name.clone()).unwrap_or_default();
        plants.remove(tree.id);
        // A tree on its own, that falls over.
        commands.spawn((
            LoosePlant { plants: foliage.plants.clone(), kind },
            Transform::from_translation(tree.at).with_rotation(tree.turn).with_scale(Vec3::splat(tree.size)),
            Body::default(),
            Collider::capsule(0.3, 5.0),
        ));
    }
}
```

## The sky

```json
{ "id": "sky", "components": {
    "Sky": {},
    "DayTime": { "hour": 8, "day_length": 1200 },
    "Weather": { "random": ["clear", "clear", "cloudy", "rain"], "lasts": [120, 300] } } }
```

* `Sky` colors the background, lights the scene and casts the shadows, so you need no
  `Light` of your own. It has colors for the `day`, the `sunset` and the
  `night`, any number of suns and moons in `bodies`, `stars`, `clouds` and the `haze`
  that hides what is far. A panorama `picture` can replace the drawn sky.
* `DayTime` is the hour, from 0 to 24. `skip(8.0)` sleeps until morning, `is_between(20.0, 5.0)`
  is the night.
* `Weather` blends from one `kind` into the next: `clear`, `cloudy`, `rain`, `storm`, `snow`,
  `fog` and `dust`. A `file` adds your own kinds, such as acid rain, with their own colors, wind,
  lightning and sounds. Rain and snow stay out from under roofs.
* What the weather does to the game is up to you: `WeatherNow` has how hard it rains right now, and
  the resource `Wind` which way it blows.

## Water

```json
{ "id": "sea", "components": { "Transform": {}, "Water": { "waves": 0.4 } } },
{ "id": "lake", "components": { "Transform": { "translation": [300, 42, 80] }, "Water": { "size": [120, 90], "waves": 0.03 } } },
{ "id": "river", "components": { "Transform": {},
    "Water": { "points": [[0, 40, 0, 6], [60, 32, 20, 8], [140, 1, 30, 14]], "flow": 3 } } }
```

Without a `size` it is a sea without an end. A river goes down along its `points`: x, y, z
and how wide it is there. Waves get higher with the wind. Shores have foam, one
sees the ground through shallow water, and it gets dark below.

What has `Floats` floats, tips over with the waves and drifts with the current:

```json
{ "id": "raft", "components": { "Transform": { "translation": [0, 2, 0], "scale": [2.4, 0.5, 3.2] },
    "Mesh": {}, "Body": {}, "Collider": {}, "Floats": { "density": 0.35 } } }
```

On a `Character` it makes a swimmer: set `Character::swim` to go up and down. `InLiquid`
tells how deep something is in, and `LiquidTouched` that it went in or came out.
`Waters` in a system answers for places: `waters.surface(x, z)` and `waters.depth(point)`.

## Worlds that change

`WorldValues` are numbers that change slowly, such as heat, oxygen or how alive a planet
is. A file says what follows them:

```json
{ "id": "planet", "components": { "WorldValues": { "rules": "planet.values.json" } } }
```

```json
{ "format": 1,
  "values": { "life": { "range": [0, 1] } },
  "links": [
    { "value": "life", "entity": "sky", "field": "Sky.day.top",
      "points": [[0, [0.3, 0.17, 0.1]], [0.45, [0.09, 0.27, 0.6]]] },
    { "value": "life", "entity": "sea", "field": "Transform.translation.1", "points": [[0.2, -120], [0.6, 0]] },
    { "value": "life", "entity": "land", "field": "Terrain.amounts.grass", "points": [[0.45, 0], [0.8, 1]] },
    { "value": "life", "entity": "land", "field": "Foliage.amounts.tree", "points": [[0.65, 0], [1, 1]] },
    { "value": "life", "entity": "sky", "field": "Weather.random",
      "points": [[0, ["clear", "dust"]], [0.25, ["clear", "rain"]]] } ],
  "stages": [ { "name": "First rain", "value": "life", "at": 0.25 } ] }
```

* `entity` is the `name` of a node, and `field` is any field of any component, your own too. Without
  an `entity` it is a resource, or on the entity with the values.
* Numbers and colors go smoothly from point to point. Anything else changes when its point is reached.
* Grass and trees come one by one, in patches, and go the same way.
* `values.grow("life", 0.001)` changes it every second, `go_to("life", 1.0, 300.0)` takes five minutes for it, and
  `set` does it at once.
* A `StageReached` message comes when a stage is reached, and again when it is lost.

For a garden in the desert, use a second one with a `radius`. It changes the values around it, and
`ValuesAt` tells a system what they are at a place. A link with `"seen": true` follows the
value where the camera is.

## Levels, saved games and far places

* Each [level](whole-games.md#several-places-at-once) has its own land, sky, wind, water and values. One sees those
  where the camera is. `waters.level(l)`, `values.level(l)` and `wind.level(l)` ask about another one.
* [Saved games](whole-games.md#saved-games) hold what was dug, painted, felled and planted, by themselves. Put
  `Persistent` on the node with the `DayTime`, `Weather` and `WorldValues`, so that they are saved too.
* Land and waves stay where they are when a [`MovingOrigin`](whole-games.md#very-far-away) moves.
* Friends who [play together](multiplayer.md) stand on the same land: put `Shared` on the node with the `Terrain`, and on
  the one with the `DayTime`, `Weather` and `WorldValues`. The host digs and fells; the others ask it to.

## In the editor

Turn on `editor-tools` and the **Landscape** panel appears. Select a node with a `Terrain`.

* **Sculpt** follows the mouse: raise, lower, flatten, smooth, roughen, paint, cut and fill holes. Shift does the
  opposite, and Ctrl smooths.
* **Plant** sows a kind of plant, clears plants, or puts a single one. Shift clears.
* Each stroke is one undo step. It is saved as text in `lands/`, in the files that `Terrain::changes` and
  `Foliage::changes` name. The game reads them without the editor.

Scripts and AI agents do the same:

```json
{"action": "terrain.sculpt", "args": {"centers": [[0, 0], [80, 20]], "mode": "flatten", "height": 12, "radius": 8}}
{"action": "terrain.sculpt", "args": {"centers": [[40, 10]], "mode": "paint", "ground": "rock", "radius": 5}}
{"action": "terrain.plant", "args": {"centers": [[120, 40]], "mode": "sow", "kind": "tree", "radius": 30}}
{"action": "terrain.inspect", "args": {"at": [40, 10]}}
```

## How fast it is

Terra Nova is held to a budget at every release
([budgets.json](https://github.com/HungLo2020/Quasar/blob/main/examples/terra-nova/budgets.json)): flying low over
the green planet at 200 units a second, and going from bare to green and back in ten seconds. On a
four-core cloud machine a tick took 3 ms on average and 8 ms at worst, and the ground below was always there.
That is without drawing.

If drawing is slow, lower `FoliageQuality` first, then `Terrain::detail`, `Sky::shadow_distance` and
`WaterQuality`.
