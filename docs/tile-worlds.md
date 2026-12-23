# Big 2D worlds

Everything a 2D world seen from the side needs: more tiles than fit in memory,
edges that fit by themselves, light and darkness, water and lava, platforms and
ladders, and creatures that jump and climb after the player. Use all of it or
one part; most of it works in worlds seen from above too.

The sample [Delve](https://github.com/HungLo2020/Quasar/tree/main/examples/delve)
has it all in one small digging game:

```sh
cargo run -p delve
```

It starts with a [`TileMap`](components.md#tile-maps) and the features
`tilemap`, `physics-2d`, `navigation` and `render`. Two more are for what some
worlds have: `lights-2d` for light and darkness, and `liquid` for water and lava.

## Worlds without an end

```json
{ "id": "world", "components": {
    "TileMap": { "map": "world.tilemap.json" },
    "TileWorld": { "size": [8400, 2400], "generator": "delve", "seed": 5, "saves": "saves/1" },
    "Collider": {} } },
{ "id": "player", "components": { "TileViewer": { "range": 80 } } }
```

`TileWorld` turns the map beside it into a world whose tiles come and go in
chunks of 32 by 32 around every `TileViewer`. The map's file still says which
layers and tiles there are, and tiles in it are laid over what is generated,
for places that should always be there. `size` 0 is a world without an end.

The game makes the tiles, a chunk at a time and beside the game:

```rust
app.world_mut().resource_mut::<TileGenerators>().add("delve", |world: &TileWorld| {
    let noise = Noise::new(world.seed);
    move |chunk: &mut TileChunk| {
        let blocks = chunk.layer("blocks").unwrap();
        let stone = chunk.terrain("stone").unwrap();
        for (x, y) in chunk.places() {
            if y > 200 + (noise.perlin2(x as f32 / 40.0, 0.5) * 20.0) as i32 {
                chunk.set(blocks, x, y, stone);
            }
        }
    }
});
```

A tile may depend only on its place and the seed, since chunks are made in any
order. A tree or a mine that is bigger than a chunk is drawn whole into every
chunk it touches; what falls outside is passed over.

* `TileGrid` works as for any map. Places that aren't loaded have no tiles and
  can't be changed; `is_loaded` tells.
* Chunks that were changed are saved in the folder `saves`, one readable JSON
  file each, and nothing else is. Leave `saves` empty in a game with
  [save slots](whole-games.md#saved-games): the changes are part of its saves
  then. Without either, they last until the game ends.
* The messages `TileChunkLoaded` and `TileChunkUnloaded` are the time to put
  creatures and chests there. `TileWorldState` has numbers and problems.
* What moves where nothing is loaded falls out of the world. In a game with
  saves, mark creatures `Persistent`, and they [sleep](whole-games.md#things-that-sleep)
  until their tiles are back. Otherwise keep them near a viewer, or give them one.

## Edges that fit

Tiles can pick their own edges and corners. The map's property `autotile` names
a file:

```json
{ "terrains": {
    "dirt":  { "tileset": "blocks", "tiles": { "layout": "blob", "first": 0 }, "joins": ["stone"] },
    "stone": { "tileset": "blocks", "tiles": { "layout": "blob", "first": 47 }, "joins": ["dirt"] } } }
```

`layout` is how the tiles lie on the sheet: `blob` (47 tiles, for every mix of
sides and corners), `edges` or `corners` (16), `box` (9), `single`, or `rules`
of your own. `random` adds tiles to choose from in the same place, and `beside`
has other tiles for where two terrains meet.

It works wherever tiles change: `set_tile` in the game, `join` at the end of a
generator (chunks fit together too), and painting in the editor, where
`tilemap.paint`, `.fill` and `.flood` take a `terrain`. Any tile of a terrain
stands for all of it: `grid.terrain("dirt")` gives one.

## Light and darkness

One `Lighting2d` anywhere in the scene makes it dark where no light falls:

```json
{ "id": "light", "components": {
    "Lighting2d": { "ambient": [0.03, 0.03, 0.05], "daylight": [1, 0.97, 0.9] } } },
{ "id": "torch", "components": {
    "Transform": {}, "Light2d": { "color": [1, 0.8, 0.5], "range": 8, "flicker": 0.2 } } }
```

* Daylight falls where no tile is, not even one of a background wall, and
  shines a little way in. Ladders, platforms and tiles with the property
  `see_through` let it pass.
* A tile with the property `light` (`"#ffd2a0"`, and `light_strength`) gives
  light. Thousands of them cost no more than a few.
* `Light2d` is for what moves. With `walls` it goes `around` corners as in a
  cave, throws sharp `shadows`, or goes `through` everything; `angle` makes it a
  beam. `BlocksLight` lets a crate or a door throw shadows too.
* `Sprite::glow` keeps eyes and signs visible in the dark. The UI is never
  darkened.
* Light with `walls` is worked out for the view and 24 tiles around it, and for
  at most 384 by 384 tiles. A lamp further out than that isn't seen, however
  long its range.
* `pixel` and `levels` draw light in squares and steps, for pixel art.
  `brightest` limits what many lamps add up to.

### Light without components

The components only pass their settings on to `Lights2D`, in the module
`lights` of `quasar-render-2d` (its feature `lights`, or `lights-2d` of
`quasar`). A game that draws with a `Canvas` or with its own code calls it
itself. It darkens the picture as it is so far, so draw the world first, then
the light, then what stays bright, such as the score:

```rust
let mut tiles = GridLight::default(); // once, beside the `Lights2D`

canvas.custom_pass(LIGHT); // between the world and the score

renderer.present_with(&canvas, &textures, &mut |pass| {
    let to_clip = pass.local_to_clip();
    // Tiles of 16 pixels.
    let into = Affine3A::from_scale(Vec3::new(1.0 / 16.0, 1.0 / 16.0, 1.0));
    let scene = LightScene {
        settings: LightSettings { ambient: [0.03; 3], ..Default::default() },
        lamps: &[Lamp { at: player.extend(0.0), range: 130.0, ..Default::default() }],
        tiles: tiles.see(&grid, to_clip, into, i32::MAX),
        ..Default::default()
    };
    lights.draw(pass.gpu, pass.encoder, pass.target, to_clip, scene)?;
    Ok(())
})?;
```

* `GridLight` (feature `lights` of `quasar-tilemap`) reads the tiles of a `Grid`,
  by the same properties as above. For tiles of your own, fill a `LightTiles` with
  `read`, whenever a tile in view changed.
* `blockers` are boxes that throw shadows, `flicker` is for torches, and `glows`
  are shapes to keep bright that are already in the picture.
* `Lights2D::draw` works with any render target and any matrix; the canvas is
  only one way to call it.

## Water, lava and honey

The map's property `liquids` names a file with the kinds of liquid:

```json
{ "kinds": {
    "water": { "color": "#2f7fe0a0", "surface": "#a8d8ff" },
    "lava":  { "speed": 5, "thinnest": 0.2, "density": 3, "drag": 6,
               "color": "#ff7a18", "light": "#ffcf9a" } } }
```

A tile with the property `liquid`, such as `"water"`, stands for a place full
of it: paint lakes, or `set` them in a generator. From then on it falls,
spreads and levels out, and rests when it is still. Dig under a lake and it
runs out. Nothing is made or lost on the way.

* `TileGrid::liquid` and `set_liquid` read and change it. Solid tiles are what
  holds it.
* `Floats` makes a `Body` or a `Character` float or sink by its `density`, slows
  it down, and keeps `InLiquid` beside it: what it is in, and how deep.
* Messages: `LiquidTouched` (something went in or came out), `LiquidReached`
  (it came to a place with a tile: put the torch out) and `LiquidsMet`:

```rust
fn harden(mut met: MessageReader<LiquidsMet>, mut maps: Query<&mut TileGrid>) {
    for m in met.read() {
        let Ok(mut grid) = maps.get_mut(m.map) else { continue };
        let (x, y) = if m.liquid == "lava" { m.at } else { m.other_at };
        let _ = grid.set_liquid(x, y, Liquid::NONE);
        let _ = grid.set_tile(BLOCKS, x, y, obsidian);
    }
}
```

There is a limit on how much is worked out in one tick (`work` in the file): a
huge flood gets slower, not the game. Water doesn't push itself up the far side
of a U-shaped pipe.

The rules are a crate of their own,
[`quasar-liquid`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-liquid/README.md),
that works for any grid, and for [voxels](voxel.md#liquids).

## Platforms and ladders

Tiles with the property `platform` hold what comes from above and let through
what comes from below. Tiles with `climb` are ladders, ropes and vines; the top
of one can be stood on. Without a map, a `Collider` can be `one_way` or `climb`.

```rust
character.climb = axis(Key::KeyW, Key::KeyS) * 6.0;  // up and down a ladder
character.drop = input.0.held(Key::KeyS);            // through a platform
```

A `Character` holds on to a ladder until it jumps, steps off, lets go with
`drop` or gets to the ground. `CharacterState::climbing` picks the picture.

## Creatures that jump and climb

In a 2D game with gravity, an [`Agent`](components.md#finding-a-way) with a
`Character` walks, falls, jumps and climbs to where it goes:

```json
{ "id": "crawler", "components": {
    "Agent": { "speed": 5, "radius": 0.34, "height": 0.74, "jump": 14, "max_drop": 14, "climb": 4,
               "target": { "kind": "entity", "name": "player" } },
    "Character": {},
    "Collider": { "shape": { "kind": "capsule", "radius": 0.34, "height": 0.74 },
                  "layer": "crawler", "ignores": ["crawler"] } } }
```

* `jump` is the speed it can take off with, `climb` how fast it climbs, and
  `max_drop` how deep it dares to fall. `jump` and `climb` are 0 unless set.
  It only takes jumps that it will make, and plans again when it is pushed or
  the world changes.
* `radius` and `height` must be those of its collider.
* With a `Character` whose `gravity` is 0 it flies, straight to where it goes.
  An agent that falls needs a `Character`, not a `Body`.
* It doesn't mind water or lava, and in this view it doesn't walk around other
  agents: put them on a layer that they ignore, so that they don't block each
  other.
* `Navigation::find_path` answers with the places its feet would go.

## How much it takes

`cargo run --release -p delve -- --measure race` flies through the world at 60
tiles a second, and `--measure hunt` sets 60 crawlers on one player. On four
cores of a 2026 cloud machine both take about 3 ms of a 16.7 ms tick, and the
ground is always there. Every release is held to limits
([budgets.json](https://github.com/HungLo2020/Quasar/blob/main/examples/delve/budgets.json)).
