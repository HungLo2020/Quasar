# Tile worlds

A `TileMap` draws a map made in [Tiled](https://www.mapeditor.org/) or in the
Quasar editor. The same component scales from one screen to worlds that are
generated and saved while you play, with 2D light, flowing liquids, platforms and
ladders. The [last part](#without-components) covers the `quasar-tilemap` library
and its command-line tool.

[Delve](https://github.com/HungLo2020/Quasar/tree/main/examples/delve), a digging
game, uses everything on this page. Run it with `cargo run -p delve`.

## Setup

Turn on `tilemap` and `render` in `quasar`, plus what your game needs:

| Feature | Adds |
|---|---|
| `physics-2d` | Solid tiles, platforms and ladders |
| `navigation` | Enemies that find their way through the map |
| `lights-2d` | Light and darkness |
| `liquid` | Water, lava and other liquids |

The renderer and physics plugins set up tile maps. A server that has neither
adds `TileMapPlugin`.

## Tile maps

```json
{ "id": "level", "components": {
    "TileMap": { "map": "maps/cave.tmj", "tile_size": 1 },
    "Collider": {} } }
```

`map` is a Tiled JSON file (`.tmj`, exported [with these
settings](#what-works-from-tiled)) or a map from the [editor](editor.md)
(`.tilemap.json`). Its top left corner is at the entity, and `tile_size` is the
width of a tile in world units. Rows are counted downwards, while Y in the world
goes up. Pixels stay sharp when enlarged; set `smooth` to blend them instead.

With a `Collider` on the same entity, tiles that have the boolean property
`solid` are solid. Set the property on a layer to make all its tiles solid.
Neighboring solid tiles are joined, so characters don't catch on the edges
between them.

`layer` is the sprite layer of the map's furthest layer, and each layer in front
of it is one higher. A sprite on the same layer as some trees is sorted among
them by depth.

Tileset pictures are found relative to the map file. A map that changes on disk
is reloaded, unless the game has changed its tiles. `TileMapFiles::problems()`
lists maps that could not be loaded.

### Reading and changing tiles

Quasar adds a `TileGrid` to each map with its current tiles. Drawing, collision
and pathfinding follow any change:

<!-- sample: #[derive(Resource)] struct Dig { at: Vec3 } -->
```rust
fn dig(target: Res<Dig>, mut maps: Query<(&mut TileGrid, &TileMap, &GlobalTransform)>) {
    for (mut grid, map, place) in &mut maps {
        let (x, y) = grid.tile_at(map, place, target.at);
        if let Some(ground) = grid.layer("ground") {
            let _ = grid.set_tile(ground, x, y, 0); // 0 removes the tile
        }
    }
}
```

Tiles are identified by GID, Tiled's numbering across all tilesets of a map: the
tileset's `first_gid` plus the tile's position in it. `tile(layer, x, y)` reads
one, `is_solid(x, y)` tests for collision, `property(gid, name)` reads a tile's
properties, and `middle_of` gives a tile's position in the world.

Changes stay in memory. `TileGrid::write_to` copies them into a `Map` that you
can write to a file.

## Large worlds

Add a `TileWorld` to load the map in chunks of 32 by 32 tiles around each
`TileViewer`:

```json
{ "id": "world", "components": {
    "TileMap": { "map": "world.tilemap.json" },
    "TileWorld": { "size": [8400, 2400], "generator": "hills", "seed": 5 },
    "Collider": {} } },
{ "id": "player", "components": { "TileViewer": { "range": 80 } } }
```

`size` is in tiles; `[0, 0]` makes the world endless. `range` is how far around
the viewer tiles stay loaded. Make it larger than the screen.

The map file still defines the layers and tilesets. Tiles placed in it are laid
over the generated ones, for a hand-made village in a generated world.

### Generating tiles

A generator fills one chunk at a time. Register it under the name used in the
scene:

```rust
use quasar::core::Noise;

app.world_mut().resource_mut::<TileGenerators>().add("hills", |world: &TileWorld| {
    let noise = Noise::new(world.seed);
    move |chunk: &mut TileChunk| {
        let (Some(blocks), Some(stone)) = (chunk.layer("blocks"), chunk.terrain("stone")) else {
            return;
        };
        for (x, y) in chunk.places() {
            let surface = 200 + (noise.perlin2(x as f32 / 40.0, 0.5) * 20.0) as i32;
            if y > surface {
                chunk.set(blocks, x, y, stone);
            }
        }
    }
});
```

Generators run on background threads, and chunks are made in any order. A tile
must depend only on its position and the seed. For something larger than a chunk,
such as a tree, draw all of it into every chunk it touches; tiles outside the
chunk are ignored.

`chunk.terrain` finds a tile of an [autotile terrain](#edges-that-fit), and
`chunk.gid("tileset", number)` any other tile.

### Saving and loading

Only changed chunks are saved. There are two ways:

- With the `saves` feature, leave `TileWorld::saves` empty. The changes become
  part of the [saved game](whole-games.md).
- Otherwise, set `saves` to a folder. Each changed chunk becomes a JSON file.
  Without a folder, changes last until the game ends.

Tiles that aren't loaded read as empty and can't be changed; check with
`is_loaded(x, y)`. Use the messages `TileChunkLoaded` and `TileChunkUnloaded` to
add and remove creatures and chests. `fresh` is true when a chunk was
generated for the first time instead of read from a save.

Bodies fall through places that aren't loaded. Mark creatures `Persistent` in a
game with saves so that they [sleep](whole-games.md) until their ground is back,
keep them close to a viewer, or give them a `TileViewer` of their own.

`TileWorldState` has `stats()`, `problems()`, and `flush()` to save now. Changes that
can't be saved to the folder, on a full disk for example, stay in memory and are tried
again every two seconds, also after `saves` was set to another folder. `not_saved()`
counts those chunks. Before you remove a world, call `flush()`: on an error, keep the
world and tell the player, or give the rest up with `forget_not_saved()`.

## Edges that fit

With autotiles, you place "dirt" and Quasar picks the tile with the right edges
and corners. Set the map property `autotile` to the name of a rules file beside the
map:

```json
{ "terrains": {
    "dirt": {
      "tileset": "blocks",
      "tiles": { "layout": "blob", "first": 0, "random": { "46": [94, 95] } },
      "joins": ["stone"] },
    "stone": {
      "tileset": "blocks",
      "tiles": { "layout": "blob", "first": 47 },
      "joins": ["dirt"] } } }
```

`layout` says how the terrain's tiles are arranged in the tileset, starting at
`first`:

| Layout | Tiles | Fits |
|---|---|---|
| `single` (default) | 1 | Nothing, always the same tile |
| `box` | 9 | A 3x3 block of corners, edges and middle |
| `edges` | 16 | The four sides. The tile number adds 1 for a neighbor above, 2 right, 4 below, 8 left |
| `corners` | 16 | The four corners. Adds 1 for top right, 2 bottom right, 4 bottom left, 8 top left |
| `blob` | 47 | Every mix of sides and corners |
| `rules` | any | Your own conditions |

If the tiles are in another order, name them in `list` instead of `first`.

- `joins` lists terrains to connect to as if they were the same.
- `beside` gives other tiles to use next to a certain terrain, for transitions.
- `random` lists variants to pick from in place of a tile.
- `rules`, for the layout of that name, is a list such as `{ "tile": 3,
  "joined": ["up"], "apart": ["left"] }`. The first rule that matches wins, and
  the last must match everywhere.

Autotiling applies to `set_tile`, generated chunks and painting in the editor. Any
tile of a terrain stands for all of it, and `grid.terrain("dirt")` returns one to
place. A tile can belong to only one terrain.

## Light and darkness

One `Lighting2d` in a scene turns on 2D light. Everything without light on it
goes dark:

```json
{ "id": "light", "components": {
    "Lighting2d": { "ambient": [0.03, 0.03, 0.05], "daylight": [1, 0.97, 0.9] } } },
{ "id": "torch", "components": {
    "Transform": {}, "Light2d": { "color": [1, 0.8, 0.5], "range": 8, "flicker": 0.2 } } }
```

Daylight falls where no tile covers the sky, background walls included, and
fades out over `reach` tiles into caves. Ladders, platforms and tiles with the
property `see_through` let it pass. Set `see_through` on a layer whose tiles should
all let it pass, such as a painted backdrop. Below the world height `underground` there
is none.

Tiles glow with the property `light`, a color such as `#ffd2a0`, and
optionally `light_strength`. Use them for lava and glowing plants: thousands cost
little more than a few.

`Light2d` is for things that move, such as torches. `walls` sets how it
meets solid tiles:

| `walls` | Effect |
|---|---|
| `around` (default) | Light spreads through open space and around corners |
| `shadows` | Solid tiles cast sharp shadows. Up to 64 of these lights in view |
| `through` | Nothing stops it |

With `shadows` and `through`, an `angle` under 360 makes a beam along the
entity's X axis. Add `BlocksLight` to doors and crates to make them cast shadows
from `shadows` lights.

For a pixel-art look, `pixel` draws light in squares of that size, and `levels`
limits the number of brightness steps. `brightest` caps what overlapping lights
add up to. Set `Sprite::glow` to keep eyes and signs visible in the dark. The UI
is never darkened.

### Light without components

`quasar_render_2d::lights` (feature `lights`) does the same for a
[`Canvas`](rendering-2d.md#without-components) or any other render target. It
darkens what has been drawn so far, so put it between the world and the HUD:

<!-- sample: use quasar_render_2d::{Canvas, Renderer2D, Textures};
use quasar_render_2d::lights::*; use quasar::tilemap::{Grid, GridLight}; use quasar::math::Affine3A;
let (mut canvas, textures, mut renderer, grid, mut lights): (Canvas, Textures, Renderer2D, Grid, Lights2D) = todo!();
let mut tile_light = GridLight::default(); let player = Vec2::ZERO; -->
```rust
// Draw the world, then:
canvas.custom_pass(0);
// Draw the score.

let torch = Lamp { at: player.extend(0.0), range: 130.0, ..Lamp::default() };
renderer.present_with(&canvas, &textures, &mut |pass| {
    let to_clip = pass.local_to_clip();
    // From canvas units to tiles of 16 pixels.
    let to_tiles = Affine3A::from_scale(Vec3::new(1.0 / 16.0, 1.0 / 16.0, 1.0));
    let scene = LightScene {
        settings: LightSettings { ambient: [0.03; 3], ..LightSettings::default() },
        lamps: &[torch],
        tiles: tile_light.see(&grid, to_clip, to_tiles, i32::MAX),
        ..LightScene::default()
    };
    lights.draw(pass.gpu, pass.encoder, pass.target, to_clip, scene)?;
    Ok(())
})?;
```

Keep the `Lights2D` and the `GridLight` between frames. `GridLight` (feature
`lights` of `quasar-tilemap`) reads the tile properties above. If you store tiles
yourself, fill a `LightTiles` instead. `LightScene` also takes `blockers`, boxes
that cast shadows, and `glows`, shapes to keep bright. `flicker` gives a torch's
brightness for a time.

## Water, lava and honey

Liquids fall, spread, level out and stop when they are still. Digging under a lake
drains it, and no liquid is created or lost. List the kinds in a file beside the map
and name it in the map property `liquids`:

```json
{ "kinds": {
    "water": { "color": "#2f7fe0a0", "surface": "#a8d8ff" },
    "lava": { "speed": 5, "thinnest": 0.2, "density": 3, "drag": 6,
              "color": "#ff7a18", "light": "#ffcf9a" } } }
```

| Field | Meaning |
|---|---|
| `speed` | Tiles it falls or spreads per second |
| `thinnest` | The least that a tile holds before it stops spreading, as a part of a full tile |
| `density` | How well things float in it. Water is 1 |
| `drag` | How much it slows things down |
| `color`, `surface` | `#rrggbb`, or `#rrggbbaa` with transparency |
| `light`, `light_strength` | Makes it glow, with `lights-2d` |

To place liquid, paint tiles that have the property `liquid` set to a kind's name,
use them in a generator, or call `TileGrid::set_liquid`. `TileGrid::liquid` reads
it. Solid tiles hold it in.

Add `Floats` to a `Body` or `Character` to make it float or sink by its
`density`. While it is in a liquid it has an `InLiquid`, with the kind and how
deep it is. Set `Character::swim` to swim up or down.

These messages let you add rules:

- `LiquidTouched`: something with `Floats` entered or left a liquid.
- `LiquidReached`: liquid flowed onto a non-solid tile, such as a torch.
- `LiquidsMet`: two kinds touched. For example, to make obsidian:

<!-- sample: use quasar::liquid::Liquid; const BLOCKS: usize = 0; const OBSIDIAN: u32 = 9; -->
```rust
fn harden(mut met: MessageReader<LiquidsMet>, mut maps: Query<&mut TileGrid>) {
    for m in met.read() {
        let Ok(mut grid) = maps.get_mut(m.map) else { continue };
        let (x, y) = if m.liquid == "lava" { m.at } else { m.other_at };
        let _ = grid.set_liquid(x, y, Liquid::NONE);
        let _ = grid.set_tile(BLOCKS, x, y, OBSIDIAN);
    }
}
```

The file's `work` field (4,000 by default) limits how many tiles move per tick. A
large flood slows down instead of the game. There is no water pressure: liquid
doesn't rise on the far side of a U-shaped pipe.

`quasar-liquid` contains these rules for any grid, and [block
worlds](block-worlds.md) use them too.

## Platforms and ladders

- Tiles with the boolean property `platform` hold characters that land on them
  and let them jump through from below.
- Tiles with `climb` are ladders, ropes or vines. A character can stand on the
  top one.

Without a map, set `one_way` or `climb` on a `Collider`.

```rust
fn climb(input: Res<Input>, mut players: Query<&mut Character>) {
    let up = f32::from(input.0.held(Key::KeyW)) - f32::from(input.0.held(Key::KeyS));
    for mut player in &mut players {
        player.climb = up * 6.0; // speed on a ladder
        player.drop = input.0.held(Key::KeyS); // fall through a platform
    }
}
```

A character holds on to a ladder until it jumps, drops, steps off or reaches the
ground. `CharacterState::climbing` tells you which animation to play.

## Creatures that jump and climb

With the feature `navigation` and `NavigationPlugin`, an [`Agent`](nav.md) that also
has a `Character` with gravity walks, jumps, falls and climbs to its target:

```json
{ "id": "crawler", "components": {
    "Agent": { "speed": 5, "radius": 0.34, "height": 0.74, "jump": 14, "max_drop": 14, "climb": 4,
               "target": { "kind": "entity", "name": "player" } },
    "Character": {},
    "Collider": { "shape": { "kind": "capsule", "radius": 0.34, "height": 0.74 },
                  "layer": "crawler", "ignores": ["crawler"] } } }
```

The target's `name` is the `name` of a node in the scene file, not its `id`.

`jump` is its take-off speed, `climb` its climbing speed and `max_drop` how far it
will fall. `jump` and `climb` are 0 by default, so it only walks. `radius` and
`height` must match the collider.

A `Character` with `gravity` 0 flies to its target instead. Agents don't avoid
liquids. They also don't steer around each other in a side view: put them on a
collider layer that they ignore, as above, so they don't block each other.

## Without components

`quasar-tilemap` (feature `tilemap`, as `quasar::tilemap`) loads, queries, edits
and draws maps without the ECS:

```rust
use quasar::render_2d::{Canvas, Filter, Textures};
use quasar::tilemap::{Grid, load, render::{LoadedTilesets, View}};

let (map, root) = load("assets/maps/cave.tmj")?;
let mut textures = Textures::default();
let tilesets = LoadedTilesets::load(&map, &root, &mut textures)?;
let level = Grid::new(&map, "solid")?;

// In tiles. Tiles and layers with the property "solid" are solid.
let blocked = level.is_solid(12, 7);

let mut canvas = Canvas::new(320, 180)?;
let view = View { x: 0.0, y: 0.0, width: 320, height: 180, zoom: 1.0 };
let milliseconds = 0; // for animated tiles
for layer in 0..level.layers().len() {
    tilesets.draw_layer(&level, layer, &mut canvas, view, milliseconds, Filter::Nearest)?;
}
```

`load` finds pictures in the map's folder. When they are elsewhere, use
`AssetRoot::within`. A loaded map is a `Map`, which holds everything in the file;
`Map::set_tiles` applies a whole list of edits or none. A running game uses a `Grid`,
the type that `TileGrid` wraps: it finds tiles by layer index and is cheap to change
and to clone. For a large world, call `open`, then
`insert_chunk` and `remove_chunk`.

### Command-line tool

```sh
cargo run -p quasar-tilemap -- inspect templates/game2d/assets/maps/main.tilemap.json
```

| Command | Does |
|---|---|
| `validate MAP --assets` | Checks the map and its pictures |
| `inspect MAP` | Prints a summary |
| `build MAP --output FILE` | Writes a Quasar map with copies of its pictures |
| `convert MAP --tiled --output FILE` | Writes a Tiled file |
| `set MAP --layer ID --cell X Y --gid N --output FILE` | Changes one tile |
| `preview MAP --size W H --camera X Y --output FILE` | Draws a PNG |

The output is JSON. The exit code is 0 for success, 1 for an invalid map or a file
error, and 2 for wrong arguments.

### What works from Tiled

Quasar reads orthogonal maps saved as JSON, finite or infinite, with embedded or
external (`.tsj`) tilesets. It supports layer offset, opacity, tint, parallax and
visibility, tile animations, flipped tiles, rectangle and point objects, and
custom properties. Store tile layer data as CSV.

A map that uses anything else fails to load with an error that names the problem.
This includes group and image layers, isometric and hexagonal maps, compressed or
base64 data, tilesets made of separate images, collision shapes on tiles,
rotated or non-rectangular objects, and the XML formats (`.tmx`, `.tsx`).

Quasar's own format is described by
[`schema-v1.json`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-tilemap/schema-v1.json).
A map can have up to 4,194,304 stored tiles.
