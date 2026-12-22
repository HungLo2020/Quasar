# Block worlds

A block world is one component. Put a `VoxelWorld` in a scene and Quasar
loads the blocks around the player, lights them, turns them into geometry,
draws them together with everything else in the scene, lets things collide
with them and remembers what was built. The game brings its blocks, its
terrain and its rules.

This page starts with a small one, and then shows how a large game is put
together, with [Voxel Blocks](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks)
as the example. The crates underneath, for games that want to do it all
themselves, are in [Voxels](voxel.md).

## A first world

Ask for the feature `voxel-world` and add the plugins:

```toml
quasar = { ..., features = ["render", "physics-3d", "input", "voxel-world"] }
```

```rust
app.add_plugins((
    ComponentsPlugin::default(),
    StandardRenderPlugin::default(),
    PhysicsPlugin::three_d(),
    VoxelPlugin,
));
```

List the blocks in a text file in the asset folder:

```toml
# assets/blocks.toml
[[block]]
name = "grass"
top = "blocks/grass_top.png"      # pictures, all of one size
side = "blocks/grass_side.png"
bottom = "blocks/dirt.png"

[[block]]
name = "lamp"
color = "#ffd890"                 # or just a color
light = 14                        # 0 to 15, or [red, green, blue]
glow = [0.6, 0.5, 0.3]            # looks bright itself

[[block]]
name = "glass"
texture = "blocks/glass.png"      # the same on every side
draw = "blend"                    # see-through; "cutout" for leaves

[[block]]
name = "slab"
texture = "blocks/stone.png"
height = 0.5                      # or box = [[0, 0, 0], [1, 0.5, 1]]

[[block]]
name = "flower"
texture = "blocks/flower.png"
shape = "cross"                   # two crossed pictures
```

`dims` is how much light a block takes from what passes through, and
`solid = false` lets things walk through it. And the scene:

```json
{ "id": "land", "components": {
    "Transform": {},
    "VoxelWorld": { "blocks": "blocks.toml", "terrain": "hills", "seed": 7, "distance": 10 } } }
```

That is a world without end to walk in. A changed block file or picture shows
within a second while the game runs.

| Field | |
|---|---|
| `terrain`, `seed` | the ground: `flat`, `hills`, a kind [of the game's own](#a-games-own-terrain), or empty for nothing at all |
| `changes` | the file with what was built, by the editor or the game |
| `bottom`, `height` | the lowest blocks and how many there are above each other |
| `distance` | how far around the camera it is loaded, in chunks of 16 blocks |
| `far` | how much ground is seen beyond that, without trees and buildings; each step doubles it |
| `sky`, `sky_brightness`, `darkness`, `corner_shade` | the light |
| `shadows`, `solid` | whether it casts and gets shadows, and whether things collide with it |

The entity's `Transform` places the world and its scale is the size of a
block. There can be several worlds, also ones that turn and move.

Blocks load around the active camera, or around entities with a
`VoxelViewer` once there are any. A server gives one to each player.

## Blocks in the game's rules

The plugin adds `Voxels` to the entity: the blocks as they are now. Systems
read and change them, and light, geometry and collision follow:

```rust
fn dig(input: Res<Input>, mut worlds: Query<&mut Voxels>, eyes: Query<&GlobalTransform, With<Camera>>) {
    let (Ok(mut world), Ok(eyes)) = (worlds.single_mut(), eyes.single()) else { return };
    if input.0.mouse_pressed(MouseButton::Left)
        && let Some(hit) = world.raycast(eyes.translation(), eyes.forward(), 5.0, |_| true)
    {
        world.remove(hit.voxel);
    }
}
```

This looks from the camera into a world at the origin; the last argument can
let some blocks through, such as water. For a world that is
elsewhere, bring the ray into it with its `GlobalTransform` first.

| | |
|---|---|
| `block`, `name`, `orientation`, `light` | what is in a cell |
| `raycast`, `is_blocked`, `solid_box` | what is in the way |
| `set`, `place`, `remove`, `fill` | change blocks; `place` can turn them and puts down ones larger than a cell |
| `sculpt` | a ball or box that adds, removes, paints or smooths, along a stroke |
| `copy`, `stamp` | take a part out as a `Structure` and put it elsewhere, turned if you like |
| `restore` | the ground as it was before anyone built there |
| `edit` | any batch of changes, also of a game's own values |
| `record` | does any of these and returns how to undo it |
| `changes`, `apply_changes` | what differs from the terrain, to save and load |

What is not loaded can be changed all the same: it loads for that.

`changes()` gives a file that people can read, one box of blocks to a line:

```json
{
  "format": 1,
  "palette": ["air", "stone"],
  "channels": {
    "block": [
      [0, 5, 0, 15, 5, 3, 1],
      [4, 6, 2, 4, 6, 2, 0]
    ]
  }
}
```

Stone from (0, 5, 0) to (15, 5, 3), and air at (4, 6, 2). Name such a file in
`VoxelWorld::changes` and it is there when the world starts. Blocks are
stored by name, so the block file can grow and be sorted freely.

A `VoxelOutline` beside or below a world draws lines around blocks, for the
one the player looks at.

A tick never waits for terrain in a window: it comes in the background. Behind
a loading screen or in a test, `load_now(app.world_mut())` loads everything
around the viewers at once. A game that is stepped (tests, `--ticks`) waits by
itself, so that every run gives the same result. When a world can't start, its
entity has a `VoxelProblem` that says why.

## A game's own terrain

Give it a name, and scenes and the editor can use it:

```rust
struct Dunes { block: ChannelId<u16>, sand: u16 }

impl VoxelSource<Cube16> for Dunes {
    fn generate(&self, _: &Schema, at: IVec3, _lod: u32, chunk: &mut Chunk<Cube16>) {
        // `at` is the chunk; it covers 16 blocks from at * 16 on.
        if at.y < 0 {
            chunk.fill(self.block, self.sand);
        }
    }
}

app.world_mut().resource_mut::<VoxelTerrains>().add("dunes", |world, setup| {
    let sand = setup.blocks.find("sand").ok_or("dunes need a block 'sand'")?;
    let block = setup.channels.block;
    Ok(setup.with_source(Dunes { block, sand }))
});
```

`world` is the component, with its `seed`. The `VoxelSetup` holds everything
a world is made of, and each part can be the game's own:

| Part | Swap it for |
|---|---|
| `source` | what the ground is made of |
| `blocks` | blocks made in code: other shapes, connected ones, ones of several cells |
| `schema` | more values for each cell, such as a water level or a biome |
| `light` | other rules for how light spreads |
| `mesher` | other geometry, such as flowing water |
| `far` | the ground as seen from afar, for `VoxelWorld::far` |

What is left alone works as usual. `VoxelTerrains::always` changes a part for every
terrain at once. To check your own part against another one, see
[Swap a part, keep the game exact](exact-games.md).

## How it is drawn

Block worlds are a part of the [standard renderer](render-graph.md#standard-renderer),
named `voxels`. It draws in the same steps as models and sprites do, so a
creature behind a wall is hidden, each casts a shadow on the other, `Look`'s
fog covers both, and glass sorts with see-through models. Chunks behind solid
ground are left out.

A game can add drawing of its own, or take the place of any part: see
[A game's own drawing](render-graph.md#a-games-own-drawing). `ShaderPack`
draws the finished picture through [a pack's shaders](render-graph.md#shader-packs-data-defined-pipelines),
and `VoxelDrawing::of(world).stats()` tells what drawing cost.

A pack can have `normal` as a target. Blocks write their direction there;
models don't yet. Packs that draw the geometry itself with their own programs
need a renderer of the game's own.

## In the editor

The [editor](editor.md) shows the world with the game's own terrain and
renderer, and loads more as you fly around. A world whose terrain or pictures
are the game's own needs nothing special: a project's editor has them.

Select the world and press **Edit its blocks**, or run `voxel.open`. The
**Voxels** panel has the blocks, and the toolbar the tools. Lines show where a
click will land.

| Tool | |
|---|---|
| Voxel | click puts a block, Shift+click removes one, a drag fills a box, Ctrl+drag empties one |
| Sculpt | drag a ball or box over the ground: add, remove, paint, smooth |
| Copy | drag over an area; the panel sets how high it reaches |
| Stamp | click to put the copy down, turned as the panel says |

Each is one step to undo. Saving writes `changes`, so what you build is in the
game when it runs without the editor. Play has it before it is saved. A world
without a `changes` file gets one in `worlds/`.

Everything is an action too, for scripts and AI agents:

```json
{"action": "voxel.open"}
{"action": "voxel.fill", "args": {"from": [0, 64, 0], "to": [9, 64, 9], "block": "planks"}}
{"action": "voxel.sculpt", "args": {"centers": [[20, 64, 0], [28, 66, 4]], "radius": 5, "block": "stone"}}
{"action": "voxel.copy", "args": {"from": [0, 64, 0], "to": [9, 72, 9], "path": "parts/hut.structure.json"}}
{"action": "voxel.stamp", "args": {"path": "parts/hut.structure.json", "at": [40, 64, 0], "turn": 1}}
{"action": "doc.save"}
```

The same script gives the same file every time. `voxel.inspect {"cell": [3, 64,
3]}` tells which block is there, its light and the state of its chunk; it
also works on the game while it plays, and as a remote query `voxel.inspect`
on any running game with [remote control](tools.md).

One block takes well under a millisecond in a world 384 blocks high, and a
brush stroke a few. A test holds the editor to that at every release.

## Putting a large game together

[Voxel Blocks](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks)
is a block game with a menu, saved worlds, a second dimension, creatures, a world 384 blocks high, colored
light, flowing water, plants, data packs, a server and multiplayer. It has no loop, chunk loading, meshing or drawing
code. What is in it is a good map for a game of any kind:

1. **One plugin is the game.** `VoxelBlocks` in
   [`game.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/game.rs)
   adds Quasar's plugins, the game's resources and its systems. The window, the
   server, the tests and the editor all run that same plugin.
2. **The world is a scene.**
   [`main.scene.json`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/scenes/main.scene.json)
   has the block world, the player with a camera on it, the sun and the fog.
   Change it in the editor or by hand.
3. **What is special is given to the engine.** The game registers its terrains
   `classic` and `mountains`, with its own blocks, light rules and water
   geometry ([`world.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/world.rs),
   [`showcase.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/showcase.rs)).
4. **Rules are small systems.** `play` moves the player and digs in
   `FixedTick`, `garden_and_water` lets water flow after loading, `night_falls`
   changes the components of the light. State is in components and resources,
   where the editor and tests see it.
5. **Blocks and creatures are files.** They are lists and pictures in
   [`assets/content/base`](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks/assets/content/base),
   and what creatures do is eight small behaviours
   ([`creatures.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/creatures.rs)).
   A player's pack adds a fox without any code.
6. **Screens are states and scenes.** The menu, the loading bar and the pause
   are a scene file each, shown by a line of code
   ([`menu.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/menu.rs)).
7. **The engine keeps the worlds.** What is `Persistent` is saved, and creatures
   sleep with the ground below them. The second dimension is a `Level` in the
   scene, with a block world of its own.
8. **Friends build along.** The player has an `EachPlayer` and the block worlds a
   `Shared`. Who joins makes the land itself and gets only what was built. What
   a player does in a tick is one component, `Steering`.
9. **An editor of its own.** Three lines in
   [`editor/src/main.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/editor/src/main.rs)
   and a `quasar.toml`. The game never contains it.
10. **Limits that are checked.** `budgets.json` has the time and memory the
   game may use, and golden pictures how it must look.

[Menus, scenes, levels and saves](whole-games.md) explains 6 and 7,
[Playing together](multiplayer.md) 8, [Blocks and creatures in files](content.md)
and [small behaviours](behaviours.md) 5. To replace a part of the engine and prove that the
game stayed the same, see [Swap a part, keep the game exact](exact-games.md).
